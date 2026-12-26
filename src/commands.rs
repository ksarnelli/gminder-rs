//! What the pages can ask for. `capabilities/` decides which window may call which command.

use crate::app::{self, App, DEMO};
use crate::google::{self, Session};
use crate::model::{Calendar, Event, EventTime, Status};
use crate::store::{Settings, is_color};
use crate::{sound, windows};
use jiff::{SignedDuration, Timestamp};
use serde::{Deserialize, Serialize};
use std::sync::atomic::Ordering;
use tauri::{AppHandle, State, WebviewWindow};

type Reply<T> = Result<T, String>;

#[derive(Serialize)]
pub struct EventView {
    calendar_id: String,
    id: String,
    title: String,
    location: String,
    calendar: String,
    color: String,
    status: Status,
    quiet: bool,
    declined: bool,
    all_day: bool,
    /// Milliseconds since 1970.
    start: i64,
    end: i64,
    can_open: bool,
    can_join: bool,
}

#[derive(Serialize)]
pub struct CalendarView {
    id: String,
    name: String,
    google_name: String,
    color: String,
    enabled: bool,
    writable: bool,
    manual: bool,
    error: bool,
}

#[derive(Serialize)]
pub struct Snapshot {
    events: Vec<EventView>,
    calendars: Vec<CalendarView>,
    signed_in: bool,
    expired: bool,
    syncing: bool,
    last_sync: Option<i64>,
    error: Option<String>,
    compose: bool,
    soon_color: String,
    now_color: String,
    snooze_minutes: u32,
    last_quick_add: String,
    accent: Option<(String, String)>,
}

fn view(event: &Event, calendar: Option<&Calendar>) -> EventView {
    EventView {
        calendar_id: event.calendar_id.clone(),
        id: event.id.clone(),
        title: event.title.clone(),
        location: event.location.clone(),
        calendar: calendar.map_or_else(String::new, |c| c.display_name().into()),
        color: calendar.map_or_else(|| "#4285f4".into(), |c| c.display_color().into()),
        status: event.status,
        quiet: event.quiet,
        declined: event.declined,
        all_day: matches!(event.start, EventTime::Date(_)),
        start: event.start.instant().as_millisecond(),
        end: event.end.instant().as_millisecond(),
        can_open: event.url.is_some(),
        can_join: event.join_url.is_some(),
    }
}

#[tauri::command]
pub fn snapshot(app: State<App>) -> Snapshot {
    let state = app.state();
    let agenda = &state.agenda;
    Snapshot {
        events: agenda
            .visible()
            .into_iter()
            .map(|e| view(e, agenda.calendar(&e.calendar_id)))
            .collect(),
        calendars: agenda
            .calendars
            .iter()
            .map(|c| CalendarView {
                id: c.id.clone(),
                name: c.display_name().into(),
                google_name: c.name.clone(),
                color: c.display_color().into(),
                enabled: c.enabled,
                writable: c.writable,
                manual: c.manual,
                error: c.error,
            })
            .collect(),
        signed_in: state.token.is_some(),
        expired: state.expired,
        syncing: state.syncing,
        last_sync: state.last_sync.map(|t| t.as_millisecond()),
        error: state
            .storage_errors
            .values()
            .next()
            .cloned()
            .or_else(|| state.sync_error.clone()),
        compose: state.compose,
        soon_color: state.settings.soon.color.clone(),
        now_color: state.settings.now.color.clone(),
        snooze_minutes: state.settings.snooze_minutes,
        last_quick_add: state.settings.last_quick_add.clone(),
        accent: windows::accent(),
    }
}

/// The page has drawn itself, so its window can appear without a flash.
#[tauri::command]
pub fn ui_ready(handle: AppHandle, window: WebviewWindow) {
    windows::ready(&handle, window.label());
}

#[tauri::command]
pub fn dismiss(handle: AppHandle, app: State<App>, keys: Vec<(String, String)>) {
    app.state().agenda.dismiss(&keys);
    app.save_agenda();
    app::changed(&handle);
}

#[tauri::command]
pub fn snooze(handle: AppHandle, app: State<App>, minutes: u32) {
    let minutes = minutes.clamp(1, 1440);
    let remember = {
        let mut state = app.state();
        state.agenda.snooze_until =
            Some(Timestamp::now() + SignedDuration::from_mins(minutes.into()));
        std::mem::replace(&mut state.settings.snooze_minutes, minutes) != minutes
    };
    if remember {
        app.save_settings();
    }
    app.save_agenda();
    windows::close(&handle, "main");
}

#[tauri::command]
pub fn open_event(app: State<App>, calendar_id: String, id: String, join: bool) -> Reply<()> {
    // The page names an event; the link itself comes from our own, checked, data.
    let link = {
        let state = app.state();
        state
            .agenda
            .events
            .iter()
            .find(|e| e.calendar_id == calendar_id && e.id == id)
            .and_then(|e| if join { &e.join_url } else { &e.url }.clone())
    };
    windows::open_link(&link.ok_or("That event has no link.")?)
}

#[tauri::command]
pub fn refresh(app: State<App>) {
    app.sync_soon();
}

#[tauri::command]
pub fn clear_events(handle: AppHandle, app: State<App>) {
    app.state().agenda.events.clear();
    app.save_agenda();
    app::changed(&handle);
    app.sync_soon();
}

#[tauri::command]
pub async fn quick_add(
    handle: AppHandle,
    app: State<'_, App>,
    calendar_id: String,
    text: String,
) -> Reply<()> {
    let text = text.trim().to_owned();
    if text.is_empty() {
        return Err("Type what to add first.".into());
    }
    let session = {
        let mut state = app.state();
        if !state
            .agenda
            .calendar(&calendar_id)
            .is_some_and(|c| c.writable)
        {
            return Err("You can't add events to that calendar.".into());
        }
        state.settings.last_quick_add = calendar_id.clone();
        match (state.client.clone(), state.token.clone()) {
            (Some(client), Some(token)) => Some(Session::new(client, token)),
            _ if DEMO => None,
            _ => return Err("Sign in first.".into()),
        }
    };
    app.save_settings();
    if let Some(mut session) = session {
        tauri::async_runtime::spawn_blocking(move || session.quick_add(&calendar_id, &text))
            .await
            .map_err(|e| e.to_string())?
            .map_err(|e| match e {
                google::Error::SignIn => "Your sign-in has expired.".to_owned(),
                google::Error::Other(e) => e,
            })?;
    }
    app.sync_soon();
    app::changed(&handle);
    Ok(())
}

#[tauri::command]
pub fn open_window(handle: AppHandle, app: State<App>, name: String) {
    match name.as_str() {
        "settings" => windows::show_settings(&handle),
        "compose" => {
            app.state().compose = true;
            app::changed(&handle);
            windows::show_main(&handle, true);
        }
        _ => windows::show_main(&handle, true),
    }
}

/// Closes the window that asks.
#[tauri::command]
pub fn close_window(handle: AppHandle, window: WebviewWindow) {
    windows::close(&handle, window.label());
}

/// Tells us the quick-add box is showing, or was closed.
#[tauri::command]
pub fn composed(app: State<App>) {
    app.state().compose = false;
}

#[derive(Serialize)]
pub struct SettingsView {
    #[serde(flatten)]
    settings: Settings,
    autostart: bool,
    version: &'static str,
    /// The commit it was built from and that commit's date.
    build: &'static str,
}

#[tauri::command]
pub fn get_settings(app: State<App>) -> SettingsView {
    SettingsView {
        settings: app.state().settings.clone(),
        autostart: windows::autostart::is_on(),
        version: env!("CARGO_PKG_VERSION"),
        build: env!("GMINDER_BUILD"),
    }
}

#[tauri::command]
pub fn save_settings(
    handle: AppHandle,
    app: State<App>,
    settings: Settings,
    autostart: bool,
) -> Reply<SettingsView> {
    let (new, reload) = {
        let mut state = app.state();
        // These belong to other windows, and this page may hold old copies of them.
        let settings = Settings {
            main_bounds: state.settings.main_bounds,
            snooze_minutes: state.settings.snooze_minutes,
            last_quick_add: state.settings.last_quick_add.clone(),
            ..settings
        }
        .sanitized();
        let reload = settings.load_days != state.settings.load_days
            || settings.refresh_minutes != state.settings.refresh_minutes;
        state.settings = settings.clone();
        (settings, reload)
    };
    app.save_settings();
    windows::set_theme(&handle, new.theme);
    windows::set_on_top(&handle, new.on_top);
    if reload {
        app.sync_soon();
    }
    app.wake();
    app::changed(&handle);
    windows::autostart::set(autostart)
        .map_err(|e| format!("Couldn't change the startup setting: {e}"))?;
    Ok(get_settings(app))
}

#[derive(Serialize)]
pub struct Account {
    client_id: Option<String>,
    signed_in: bool,
    expired: bool,
    signing_in: bool,
    error: Option<String>,
}

#[tauri::command]
pub fn get_account(app: State<App>) -> Account {
    let state = app.state();
    Account {
        client_id: state.client.as_ref().map(|c| c.id.clone()),
        signed_in: state.token.is_some(),
        expired: state.expired,
        signing_in: state.signing_in.is_some(),
        error: state.sign_in_error.clone(),
    }
}

#[tauri::command]
pub fn import_client(handle: AppHandle, app: State<App>, json: String) -> Reply<()> {
    let client = google::parse_client(&json)?;
    // A sign-in only works with the client it was made with. The calendars and dismissals stay,
    // since this is most often the same account with a renewed secret.
    app::abandon_sign_in(&handle);
    if app.state().token.is_some() {
        app::sign_out(&handle, false);
    }
    app.state().client = Some(client);
    app.save_client();
    app::changed(&handle);
    Ok(())
}

/// Opens one of the Google Cloud pages that setup needs.
#[tauri::command]
pub fn open_setup_page(page: String) -> Reply<()> {
    windows::open_link(match page.as_str() {
        "api" => "https://console.cloud.google.com/apis/library/calendar-json.googleapis.com",
        "personal" => "https://console.cloud.google.com/auth/overview/personal",
        "overview" => "https://console.cloud.google.com/auth/overview",
        "audience" => "https://console.cloud.google.com/auth/audience",
        "client" => "https://console.cloud.google.com/auth/clients",
        _ => return Err("There's no such page.".into()),
    })
}

#[tauri::command]
pub fn sign_in(handle: AppHandle) -> Reply<()> {
    app::start_sign_in(&handle)
}

#[tauri::command]
pub fn cancel_sign_in(app: State<App>) {
    if let Some(cancelled) = &app.state().signing_in {
        cancelled.store(true, Ordering::Relaxed);
    }
}

#[tauri::command]
pub fn sign_out(handle: AppHandle) {
    app::sign_out(&handle, true);
}

#[derive(Deserialize)]
pub struct CalendarChange {
    enabled: Option<bool>,
    name: Option<String>,
    color: Option<String>,
}

#[tauri::command]
pub fn update_calendar(
    handle: AppHandle,
    app: State<App>,
    id: String,
    change: CalendarChange,
) -> Reply<()> {
    if change.color.as_deref().is_some_and(|c| !is_color(c)) {
        return Err("That isn't a color.".into());
    }
    let turned_on = {
        let mut state = app.state();
        let calendar = state
            .agenda
            .calendars
            .iter_mut()
            .find(|c| c.id == id)
            .ok_or("That calendar is gone.")?;
        if let Some(name) = change.name {
            let name = name.trim();
            // Emptying the name goes back to Google's.
            calendar.custom_name =
                (!name.is_empty() && name != calendar.name).then(|| name.to_owned());
        }
        if let Some(color) = change.color {
            calendar.custom_color = (color != calendar.color).then_some(color);
        }
        let turned_on = change.enabled == Some(true) && !calendar.enabled;
        calendar.enabled = change.enabled.unwrap_or(calendar.enabled);
        state.agenda.drop_orphans();
        turned_on
    };
    app.save_agenda();
    app::changed(&handle);
    if turned_on {
        app.sync_soon();
    }
    Ok(())
}

#[tauri::command]
pub fn add_calendar(handle: AppHandle, app: State<App>, id: String) -> Reply<()> {
    let id = id.trim().to_owned();
    if id.is_empty() || !id.contains('@') || id.contains(char::is_whitespace) {
        return Err("A calendar ID looks like an email address.".into());
    }
    {
        let mut state = app.state();
        if state.agenda.calendar(&id).is_some() {
            return Err("That calendar is already in the list.".into());
        }
        state.agenda.calendars.push(Calendar {
            name: id.clone(),
            id,
            color: "#4285f4".into(),
            enabled: true,
            manual: true,
            ..Default::default()
        });
    }
    app.save_agenda();
    app::changed(&handle);
    app.sync_soon();
    Ok(())
}

#[tauri::command]
pub fn remove_calendar(handle: AppHandle, app: State<App>, id: String) {
    {
        let mut state = app.state();
        // The account's own calendars would only come back; those get switched off instead.
        state.agenda.calendars.retain(|c| !(c.manual && c.id == id));
        state.agenda.drop_orphans();
    }
    app.save_agenda();
    app::changed(&handle);
}

#[tauri::command]
pub fn list_sounds() -> Vec<String> {
    sound::windows_sounds()
}

#[tauri::command]
pub async fn pick_sound(window: WebviewWindow) -> Reply<Option<String>> {
    let picked = rfd::AsyncFileDialog::new()
        .set_parent(&window)
        .set_title("Choose an alert sound")
        .add_filter("Wave audio", &["wav"])
        .pick_file()
        .await;
    let Some(path) = picked.and_then(|f| f.path().to_str().map(String::from)) else {
        return Ok(None);
    };
    if sound::is_playable(&path) {
        Ok(Some(path))
    } else {
        Err("Choose a .wav file on this PC, not on the network.".into())
    }
}

#[tauri::command]
pub fn test_sound(path: String) {
    sound::play(&path);
}

#[tauri::command]
pub fn list_voices() -> Vec<sound::Voice> {
    sound::voices()
}

#[tauri::command]
pub fn test_voice(voice: String) {
    sound::speak(vec!["Standup starts in 10 minutes".into()], voice);
}
