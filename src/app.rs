//! The running app: shared state, the reminder clock and syncing.
//!
//! Lock order: `App::saving`, then `App::state`. Never touch a window while holding `state`,
//! because window calls wait for the main thread, which may itself be waiting for `state`.

use crate::google::{self, Session};
use crate::legacy::Legacy;
use crate::model::{Agenda, Alert, Status, Window, spoken};
use crate::store::{self, Client, Settings};
use crate::{sound, windows};
use jiff::{SignedDuration, Timestamp};
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration as StdDuration;
use tauri::{AppHandle, Emitter, Manager};

pub const DEMO: bool = cfg!(feature = "demo");

const SETTINGS: &str = "settings";
const AGENDA_FILE: &str = "agenda.bin";
const CLIENT_FILE: &str = "client.bin";
const TOKEN_FILE: &str = "token.bin";

#[derive(Default)]
pub struct State {
    pub settings: Settings,
    pub agenda: Agenda,
    pub client: Option<Client>,
    pub token: Option<String>,
    /// Goes up on sign-in and sign-out, so that a sync that was under way can tell its
    /// results belong to an account that's no longer here.
    pub account: u64,
    /// Google turned the saved sign-in down.
    pub expired: bool,
    /// Set while the browser sign-in is open; storing `true` in it cancels.
    pub signing_in: Option<Arc<AtomicBool>>,
    pub sign_in_error: Option<String>,
    pub syncing: bool,
    /// A refresh was asked for while one was running, which may already have missed the change.
    pub sync_again: bool,
    pub last_sync: Option<Timestamp>,
    pub sync_error: Option<String>,
    /// Problems with saved data, by file.
    pub storage_errors: BTreeMap<&'static str, String>,
    /// The next main window should open with the quick-add box showing.
    pub compose: bool,
    pub failures: u32,
    pub next_sync: Option<Timestamp>,
}

pub struct App {
    state: Mutex<State>,
    saving: Mutex<()>,
    wake: Sender<()>,
}

impl App {
    pub fn new() -> (Self, Receiver<()>) {
        let (wake, woken) = channel();
        let state = if DEMO { crate::demo::state() } else { load() };
        let app = Self {
            state: Mutex::new(state),
            saving: Mutex::new(()),
            wake,
        };
        (app, woken)
    }

    pub fn state(&self) -> MutexGuard<'_, State> {
        // A panic while holding the lock aborts the release build; in tests, carry on.
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Asks the clock thread to look at the time and the sync schedule right away.
    pub fn wake(&self) {
        let _ = self.wake.send(());
    }

    pub fn sync_soon(&self) {
        let mut state = self.state();
        state.next_sync = None;
        state.failures = 0;
        state.sync_again = state.syncing;
        drop(state);
        self.wake();
    }

    /// Runs `save` with a copy of what `pick` selects, one save at a time and in order.
    fn persist<T>(
        &self,
        file: &'static str,
        pick: impl FnOnce(&State) -> T,
        save: impl FnOnce(T) -> store::Result<()>,
    ) {
        if DEMO {
            return;
        }
        let _saving = self.saving.lock().unwrap_or_else(|e| e.into_inner());
        let copy = pick(&self.state());
        let result = save(copy);
        let mut state = self.state();
        match result {
            Ok(()) => state.storage_errors.remove(file),
            Err(e) => state.storage_errors.insert(file, e),
        };
    }

    pub fn save_agenda(&self) {
        self.persist(
            AGENDA_FILE,
            |s| s.agenda.clone(),
            |agenda| store::save_secret(AGENDA_FILE, &agenda),
        );
    }

    pub fn save_settings(&self) {
        self.persist(
            SETTINGS,
            |s| s.settings.clone(),
            |settings| store::save_settings(&settings),
        );
    }

    pub fn save_client(&self) {
        self.persist(
            CLIENT_FILE,
            |s| s.client.clone(),
            |client| match client {
                Some(client) => store::save_secret(CLIENT_FILE, &client),
                None => store::delete(CLIENT_FILE),
            },
        );
    }

    pub fn save_token(&self) {
        self.persist(
            TOKEN_FILE,
            |s| s.token.clone(),
            |token| match token {
                Some(token) => store::save_secret(TOKEN_FILE, &token),
                None => store::delete(TOKEN_FILE),
            },
        );
    }
}

fn load() -> State {
    let (settings, problem) = store::load_settings();
    let mut problems: Vec<String> = problem.into_iter().collect();
    let mut state = State {
        settings,
        ..Default::default()
    };
    match store::load_secret(CLIENT_FILE) {
        Ok(client) => state.client = client,
        Err(e) => problems.push(e),
    }
    match store::load_secret(TOKEN_FILE) {
        Ok(token) => state.token = token,
        Err(e) => problems.push(e),
    }
    match store::load_secret(AGENDA_FILE) {
        Ok(agenda) => state.agenda = agenda.unwrap_or_default(),
        Err(e) => problems.push(e),
    }
    if !problems.is_empty() {
        // Under a name no save uses, so it stays up for as long as we run.
        state.storage_errors.insert("load", problems.join(" "));
    }
    state
}

/// Tells every open window to fetch a new snapshot.
pub fn changed(handle: &AppHandle) {
    let _ = handle.emit("changed", ());
    update_tooltip(handle);
}

fn update_tooltip(handle: &AppHandle) {
    let now = Timestamp::now();
    let text = {
        let app = handle.state::<App>();
        let state = app.state();
        if state.token.is_none() || state.expired {
            "GMinder: sign in to get reminders".to_owned()
        } else {
            state
                .agenda
                .visible()
                .into_iter()
                .find(|e| e.start.instant() > now && !e.start.is_date() && !e.quiet)
                .map_or_else(|| "GMinder".to_owned(), |e| spoken(e, now))
        }
    };
    if let Some(tray) = handle.tray_by_id("tray") {
        // Windows cuts tooltips off at 127 characters.
        let _ = tray.set_tooltip(Some(text.chars().take(120).collect::<String>()));
    }
}

/// Runs the reminder clock until the app exits.
pub fn run_clock(handle: AppHandle, woken: Receiver<()>) {
    std::thread::spawn(move || {
        let mut last_minute = None;
        loop {
            let now = Timestamp::now();
            let alerted = tick(&handle, now);
            let minute = now.as_second() / 60;
            if alerted || last_minute != Some(minute) {
                last_minute = Some(minute);
                changed(&handle);
            }
            sync_if_due(&handle, now);

            // Wake on the minute, when things become due, and at least every 15 seconds: the
            // wait doesn't count time asleep, so this is how fast a resumed PC catches up.
            let now = Timestamp::now();
            let to_minute = 60_000 - now.as_millisecond().rem_euclid(60_000);
            let wait = StdDuration::from_millis(to_minute.clamp(5, 15_000).unsigned_abs());
            match woken.recv_timeout(wait) {
                Ok(()) => {
                    while woken.try_recv().is_ok() {}
                    // Whatever changed may show, even if nothing alerts.
                    last_minute = None;
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return,
            }
        }
    });
}

/// Moves every event along and raises whatever alerts are due.
fn tick(handle: &AppHandle, now: Timestamp) -> bool {
    let app = handle.state::<App>();
    let mut popup = false;
    let mut play = None;
    let mut say = Vec::new();
    let voice;
    let alerts = {
        let mut state = app.state();
        let settings = state.settings.clone();
        voice = settings.voice.clone();
        let alerts = state.agenda.tick(now, &settings.rules());
        for (alert, event) in &alerts {
            let how = match alert {
                Alert::Soon => &settings.soon,
                Alert::Now | Alert::Missed => &settings.now,
            };
            popup |= how.popup;
            if how.sound {
                play = Some(settings.sound.clone());
            }
            // After a week away, nobody wants a week of meetings read out.
            if how.speak && *alert != Alert::Missed {
                say.push(spoken(event, now));
            }
        }
        if state.agenda.snooze_until.is_some_and(|until| until <= now) {
            state.agenda.snooze_until = None;
            let still_due = state
                .agenda
                .visible()
                .iter()
                .any(|e| !e.quiet && e.status != Status::Future);
            if still_due {
                popup = true;
                if settings.soon.sound || settings.now.sound {
                    play = Some(settings.sound);
                }
            }
        }
        if popup {
            state.agenda.snooze_until = None;
        }
        popup || !alerts.is_empty()
    };
    if popup {
        windows::show_main(handle, false);
    }
    if let Some(path) = play {
        sound::play(&path);
    }
    if !say.is_empty() {
        sound::speak(say, voice);
    }
    if alerts {
        app.save_agenda();
    }
    alerts
}

fn sync_if_due(handle: &AppHandle, now: Timestamp) {
    let app = handle.state::<App>();
    let (session, account) = {
        let mut state = app.state();
        if DEMO || state.syncing || state.expired || state.next_sync.is_some_and(|at| at > now) {
            return;
        }
        let (Some(client), Some(token)) = (state.client.clone(), state.token.clone()) else {
            return;
        };
        state.syncing = true;
        (Session::new(client, token), state.account)
    };
    changed(handle);
    let handle = handle.clone();
    std::thread::spawn(move || {
        let result = sync(&handle, session, account);
        finish_sync(&handle, account, result);
    });
}

/// Downloads everything. Stops, changing nothing more, if the account changes under way.
fn sync(handle: &AppHandle, mut session: Session, account: u64) -> Result<(), google::Error> {
    let app = handle.state::<App>();
    let fetched = session.calendars()?;
    let (calendars, legacy) = {
        let mut state = app.state();
        if state.account != account {
            return Ok(());
        }
        let first = state.agenda.calendars.is_empty();
        state.agenda.merge_calendars(fetched);
        let calendars = &state.agenda.calendars;
        let legacy = calendars
            .iter()
            .any(|c| c.enabled && !c.carried_over || first)
            .then(Legacy::load)
            .flatten();
        if let Some(legacy) = legacy.as_ref().filter(|_| first) {
            legacy.apply_calendars(&mut state.agenda);
        }
        (state.agenda.calendars.clone(), legacy)
    };

    let mut problem = None;
    for calendar in calendars.iter().filter(|c| c.enabled) {
        let (days, window_start) = (app.state().settings.load_days, Timestamp::now());
        let window = Window::starting_today(window_start, days);
        let result = session.events(calendar, window);
        let mut state = app.state();
        if state.account != account {
            return Ok(());
        }
        let failed = result.is_err();
        if let Some(c) = state
            .agenda
            .calendars
            .iter_mut()
            .find(|c| c.id == calendar.id)
        {
            c.error = failed;
        }
        match result {
            Ok(events) => {
                state.agenda.merge_events(&calendar.id, events, window);
                if !calendar.carried_over {
                    if let Some(legacy) = &legacy {
                        legacy.apply_dismissed(&mut state.agenda, &calendar.id);
                    }
                    let mut calendars = state.agenda.calendars.iter_mut();
                    if let Some(c) = calendars.find(|c| c.id == calendar.id) {
                        c.carried_over = true;
                    }
                }
            }
            Err(google::Error::SignIn) => return Err(google::Error::SignIn),
            // One broken calendar shouldn't hold up the others.
            Err(google::Error::Other(e)) => {
                problem = Some(google::Error::Other(format!(
                    "{}: {e}",
                    calendar.display_name()
                )));
            }
        }
    }
    problem.map_or(Ok(()), Err)
}

fn finish_sync(handle: &AppHandle, account: u64, result: Result<(), google::Error>) {
    let app = handle.state::<App>();
    let now = Timestamp::now();
    let mut just_expired = false;
    {
        let mut state = app.state();
        state.syncing = false;
        if state.account == account {
            let every = i64::from(state.settings.refresh_minutes);
            let wait = match result {
                Ok(()) => {
                    state.failures = 0;
                    state.sync_error = None;
                    state.last_sync = Some(now);
                    every
                }
                Err(google::Error::SignIn) => {
                    just_expired = true;
                    state.expired = true;
                    state.sync_error = None;
                    every
                }
                Err(google::Error::Other(e)) => {
                    // Try again after 1, 2, 4... minutes, up to the normal pace.
                    let backoff = 1i64 << state.failures.min(10);
                    state.failures += 1;
                    state.sync_error = Some(e);
                    backoff.min(every)
                }
            };
            let again = std::mem::take(&mut state.sync_again);
            state.next_sync = (!again).then(|| now + SignedDuration::from_mins(wait));
        }
    }
    app.save_agenda();
    changed(handle);
    app.wake();
    if just_expired {
        // Without this, reminders would just quietly stop.
        windows::show_main(handle, false);
    }
}

/// Opens the browser to sign in, and follows up in the background.
pub fn start_sign_in(handle: &AppHandle) -> Result<(), String> {
    if DEMO {
        return Err("Signing in is off in the demo.".into());
    }
    let app = handle.state::<App>();
    let cancelled = Arc::new(AtomicBool::new(false));
    let client = {
        let mut state = app.state();
        let client = state
            .client
            .clone()
            .ok_or("Import your Google OAuth client first.")?;
        if let Some(previous) = state.signing_in.replace(cancelled.clone()) {
            previous.store(true, Ordering::Relaxed);
        }
        state.sign_in_error = None;
        client
    };
    windows::set_on_top(handle, false);
    changed(handle);

    let handle = handle.clone();
    std::thread::spawn(move || {
        let app = handle.state::<App>();
        let result = google::sign_in(&client, &cancelled, windows::open_link);
        let on_top = {
            let mut state = app.state();
            // A newer attempt has taken over; this one no longer has a say.
            if !state
                .signing_in
                .as_ref()
                .is_some_and(|current| Arc::ptr_eq(current, &cancelled))
            {
                return;
            }
            state.signing_in = None;
            match result {
                Ok(token) => {
                    state.token = Some(token);
                    state.account += 1;
                    state.expired = false;
                    state.sync_error = None;
                }
                Err(google::Error::Other(e)) => state.sign_in_error = Some(e),
                Err(google::Error::SignIn) => {
                    state.sign_in_error = Some("Google turned the sign-in down. Try again.".into());
                }
            }
            state.settings.on_top
        };
        app.save_token();
        windows::set_on_top(&handle, on_top);
        windows::show_settings(&handle);
        changed(&handle);
        app.sync_soon();
    });
    Ok(())
}

/// Ends the sign-in. With `forget`, calendars and events go too.
pub fn sign_out(handle: &AppHandle, forget: bool) {
    let app = handle.state::<App>();
    let token = {
        let mut state = app.state();
        state.account += 1;
        state.expired = false;
        state.last_sync = None;
        state.sync_error = None;
        if forget {
            state.agenda = Agenda::default();
        }
        state.token.take()
    };
    app.save_token();
    app.save_agenda();
    changed(handle);
    if let Some(token) = token.filter(|_| !DEMO) {
        std::thread::spawn(move || google::revoke(&token));
    }
}

/// Drops a sign-in that's still open in the browser; its thread then finds itself replaced.
pub fn abandon_sign_in(handle: &AppHandle) {
    let app = handle.state::<App>();
    let on_top = {
        let mut state = app.state();
        let Some(cancelled) = state.signing_in.take() else {
            return;
        };
        cancelled.store(true, Ordering::Relaxed);
        state.settings.on_top
    };
    windows::set_on_top(handle, on_top);
}
