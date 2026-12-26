//! Calendars, events and the reminder rules. Pure logic: no I/O and no clock of its own.

use jiff::{SignedDuration, Timestamp, civil::Date, tz::TimeZone};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

/// Finished events that were never dismissed stay listed this long.
const KEEP_PAST_DAYS: i64 = 30;

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug, Default)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    #[default]
    Future,
    /// A reminder has come due, but the event has not started.
    Soon,
    Now,
    Past,
    Dismissed,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Alert {
    Soon,
    Now,
    /// The event came and went unannounced, because the PC was asleep or off.
    Missed,
}

/// All-day events have a date and no time zone; everything else is an instant.
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "snake_case")]
pub enum EventTime {
    Date(Date),
    At(Timestamp),
}

impl EventTime {
    /// The moment it stands for in the PC's current time zone.
    pub fn instant(self) -> Timestamp {
        match self {
            Self::Date(date) => local_midnight(date),
            Self::At(at) => at,
        }
    }

    pub fn is_date(self) -> bool {
        matches!(self, Self::Date(_))
    }
}

/// Midnight, or the first moment after it on days when a clock change skips it.
pub fn local_midnight(date: Date) -> Timestamp {
    date.to_zoned(TimeZone::system())
        .map_or(Timestamp::MAX, |midnight| midnight.timestamp())
}

pub fn local_date(at: Timestamp) -> Date {
    at.to_zoned(TimeZone::system()).date()
}

const fn days(count: i64) -> SignedDuration {
    SignedDuration::from_hours(24 * count)
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug)]
pub struct Reminder {
    pub minutes: i64,
    pub fired: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Event {
    pub id: String,
    pub calendar_id: String,
    pub title: String,
    pub location: String,
    pub start: EventTime,
    pub end: EventTime,
    /// The event's page in Google Calendar.
    pub url: Option<String>,
    /// The video meeting, if there is one.
    pub join_url: Option<String>,
    pub reminders: Vec<Reminder>,
    #[serde(default)]
    pub status: Status,
    /// We knew of the event before it started, so missing it would be our fault.
    #[serde(default)]
    pub known_ahead: bool,
    #[serde(default)]
    pub missed: bool,
}

impl Event {
    /// The end, but never before the start plus a minute, so an event with no length still
    /// spends a moment as `Now` and gets its alert.
    fn effective_end(&self) -> Timestamp {
        self.end
            .instant()
            .max(self.start.instant() + SignedDuration::from_mins(1))
    }

    /// Moves the event to the status it should have at `now` and says whether to alert.
    pub fn tick(&mut self, now: Timestamp, soon_minutes: i64) -> Option<Alert> {
        if self.status == Status::Dismissed {
            return None;
        }
        let before = self.status;
        let start = self.start.instant();

        if now >= start {
            self.status = if now < self.effective_end() {
                Status::Now
            } else {
                Status::Past
            };
            return match (before, self.status) {
                (Status::Now, Status::Now) => None,
                (_, Status::Now) => Some(Alert::Now),
                (Status::Future, _) if self.known_ahead => {
                    self.missed = true;
                    Some(Alert::Missed)
                }
                _ => None,
            };
        }
        self.known_ahead = true;

        let due = |minutes: i64| start - SignedDuration::from_mins(minutes) <= now;
        let mut newly_fired = false;
        let soon = if self.reminders.is_empty() {
            due(soon_minutes)
        } else {
            for reminder in &mut self.reminders {
                if !reminder.fired && due(reminder.minutes) {
                    reminder.fired = true;
                    newly_fired = true;
                }
            }
            self.reminders.iter().any(|r| r.fired)
        };
        self.status = if soon { Status::Soon } else { Status::Future };
        // Every reminder on an event alerts, not only the first.
        (soon && (before != Status::Soon || newly_fired)).then_some(Alert::Soon)
    }

    /// Takes over what Google says now, keeping what the user has already seen or dismissed.
    fn update_from(&mut self, fresh: Event) {
        let moved = self.start != fresh.start;
        let mut reminders = fresh.reminders;
        if !moved {
            for reminder in &mut reminders {
                reminder.fired = self
                    .reminders
                    .iter()
                    .any(|old| old.fired && old.minutes == reminder.minutes);
            }
        }
        // A new start time deserves new reminders, even if the old time was dismissed.
        let status = if moved { Status::Future } else { self.status };
        *self = Event {
            reminders,
            status,
            known_ahead: self.known_ahead && !moved,
            missed: self.missed && !moved,
            ..fresh
        };
    }

    /// The same meeting often sits on more than one calendar; those copies count as one.
    pub fn same_meeting(&self, other: &Event) -> bool {
        self.start == other.start && self.title == other.title
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct Calendar {
    pub id: String,
    /// The name and color from Google.
    pub name: String,
    pub color: String,
    /// What the user chose instead, if anything.
    #[serde(default)]
    pub custom_name: Option<String>,
    #[serde(default)]
    pub custom_color: Option<String>,
    pub enabled: bool,
    #[serde(default)]
    pub writable: bool,
    /// Added by ID, so it is not expected in the account's calendar list.
    #[serde(default)]
    pub manual: bool,
    #[serde(default)]
    pub default_reminders: Vec<i64>,
    #[serde(default)]
    pub error: bool,
    /// What the original app had dismissed here has been taken over.
    #[serde(default)]
    pub carried_over: bool,
}

impl Calendar {
    pub fn display_name(&self) -> &str {
        self.custom_name.as_deref().unwrap_or(&self.name)
    }

    pub fn display_color(&self) -> &str {
        self.custom_color.as_deref().unwrap_or(&self.color)
    }
}

/// The span of time a download covered.
#[derive(Clone, Copy, Debug)]
pub struct Window {
    pub from: Timestamp,
    pub to: Timestamp,
}

impl Window {
    pub fn starting_today(now: Timestamp, days: u32) -> Self {
        let today = local_date(now);
        let last = today
            .checked_add(self::days(days.max(1).into()))
            .unwrap_or(today);
        Self {
            from: local_midnight(today),
            to: local_midnight(last),
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct Agenda {
    pub calendars: Vec<Calendar>,
    pub events: Vec<Event>,
    #[serde(default)]
    pub snooze_until: Option<Timestamp>,
}

impl Agenda {
    /// Whether a reminder is out for something that isn't over.
    pub fn has_active(&self) -> bool {
        self.visible()
            .iter()
            .any(|e| matches!(e.status, Status::Soon | Status::Now))
    }

    pub fn calendar(&self, id: &str) -> Option<&Calendar> {
        self.calendars.iter().find(|c| c.id == id)
    }

    /// Brings the calendar list in line with the account, keeping the user's choices.
    pub fn merge_calendars(&mut self, fetched: Vec<Calendar>) {
        let mut old: HashMap<String, Calendar> = std::mem::take(&mut self.calendars)
            .into_iter()
            .map(|c| (c.id.clone(), c))
            .collect();
        for mut calendar in fetched {
            if let Some(known) = old.remove(&calendar.id) {
                calendar.custom_name = known.custom_name;
                calendar.custom_color = known.custom_color;
                calendar.enabled = known.enabled;
                calendar.error = known.error;
                calendar.carried_over = known.carried_over;
            }
            self.calendars.push(calendar);
        }
        let mut manual: Vec<_> = old.into_values().filter(|c| c.manual).collect();
        manual.sort_by(|a, b| a.id.cmp(&b.id));
        self.calendars.extend(manual);
        self.drop_orphans();
    }

    /// Removes events whose calendar is gone. Those of a calendar that's only switched off stay,
    /// hidden, so that what was dismissed is still dismissed when it's switched on again.
    pub fn drop_orphans(&mut self) {
        let known: HashSet<&str> = self.calendars.iter().map(|c| c.id.as_str()).collect();
        self.events
            .retain(|e| known.contains(e.calendar_id.as_str()));
    }

    /// Merges one calendar's complete, successful download.
    pub fn merge_events(&mut self, calendar_id: &str, fetched: Vec<Event>, window: Window) {
        // The calendar may have been switched off or removed while its download was running.
        if !self.calendar(calendar_id).is_some_and(|c| c.enabled) {
            return;
        }
        let mut fresh: HashMap<String, Event> =
            fetched.into_iter().map(|e| (e.id.clone(), e)).collect();
        let keep_from = window.from - days(KEEP_PAST_DAYS);
        self.events.retain_mut(|event| {
            if event.calendar_id != calendar_id {
                return true;
            }
            if let Some(update) = fresh.remove(&event.id) {
                event.update_from(update);
                return true;
            }
            // Google only lists events that end after the window opens. One that ended earlier
            // is history, so its absence means nothing; any other was deleted or moved away.
            let end = event.effective_end();
            end <= window.from && end > keep_from && event.status != Status::Dismissed
        });
        let mut new: Vec<_> = fresh.into_values().collect();
        new.sort_by(|a, b| a.id.cmp(&b.id));
        self.events.extend(new);
    }

    /// Advances every event. Returns the alerts to raise, one per meeting.
    pub fn tick(
        &mut self,
        now: Timestamp,
        soon_minutes: i64,
        dismiss_past: bool,
    ) -> Vec<(Alert, Event)> {
        let off = self.switched_off();
        let mut alerts: Vec<(Alert, Event)> = Vec::new();
        for event in &mut self.events {
            if off.contains(&event.calendar_id) {
                // Keep up silently, so that switching it on doesn't raise everything it missed.
                event.tick(now, soon_minutes);
                event.missed = false;
                continue;
            }
            if let Some(alert) = event.tick(now, soon_minutes)
                && !alerts.iter().any(|(_, e)| e.same_meeting(event))
            {
                alerts.push((alert, event.clone()));
            }
            // One that went by unannounced stays until the user has seen it.
            if dismiss_past && event.status == Status::Past && !event.missed {
                event.status = Status::Dismissed;
            }
        }
        alerts
    }

    fn switched_off(&self) -> HashSet<String> {
        self.calendars
            .iter()
            .filter(|c| !c.enabled)
            .map(|c| c.id.clone())
            .collect()
    }

    /// Dismisses events, and their copies on other calendars, given `(calendar, event)` IDs.
    pub fn dismiss(&mut self, keys: &[(String, String)]) {
        let targets: Vec<Event> = self
            .events
            .iter()
            .filter(|e| {
                keys.iter()
                    .any(|(cal, id)| *cal == e.calendar_id && *id == e.id)
            })
            .cloned()
            .collect();
        for event in &mut self.events {
            if targets.iter().any(|t| t.same_meeting(event)) {
                event.status = Status::Dismissed;
            }
        }
    }

    /// What to show: undismissed, one entry per meeting, all-day events first within a day.
    pub fn visible(&self) -> Vec<&Event> {
        let off = self.switched_off();
        let urgency = |e: &Event| match e.status {
            Status::Now => 0,
            Status::Soon => 1,
            Status::Past => 2,
            Status::Future | Status::Dismissed => 3,
        };
        let mut events: Vec<&Event> = self
            .events
            .iter()
            .filter(|e| e.status != Status::Dismissed && !off.contains(&e.calendar_id))
            .collect();
        // Of a meeting's copies, the most urgent comes first and is the one that's kept. Each
        // copy can have reminders of its own, and the one that alerted must be the one shown.
        events.sort_by(|a, b| {
            let key = |e: &Event| (e.start.instant(), !e.start.is_date());
            (key(a), &a.title, urgency(a), &a.id).cmp(&(key(b), &b.title, urgency(b), &b.id))
        });
        let mut seen = HashSet::new();
        events.retain(|e| seen.insert((e.start.instant(), e.start.is_date(), e.title.as_str())));
        events
    }
}

/// A sentence for the speech voice, such as "Standup starts in 10 minutes".
pub fn spoken(event: &Event, now: Timestamp) -> String {
    let start = event.start.instant();
    let title = if event.title.is_empty() {
        "An event"
    } else {
        &event.title
    };
    let upcoming = start > now;
    let minutes = (start.duration_since(now).as_secs().abs() + 30) / 60;
    if minutes == 0 {
        return format!("{title} starts now");
    }
    let plural = |n: i64, unit: &str| format!("{n} {unit}{}", if n == 1 { "" } else { "s" });
    let days = (local_date(start).duration_since(local_date(now)).as_hours() / 24).abs();
    let length = if minutes >= 24 * 60 {
        plural(days.max(1), "day")
    } else if minutes >= 60 {
        // Nobody needs "2 hours, 58 minutes" read out.
        let rounded = (minutes + 2) / 5 * 5;
        match (rounded / 60, rounded % 60) {
            (h, 0) => plural(h, "hour"),
            (h, m) => format!("{}, {}", plural(h, "hour"), plural(m, "minute")),
        }
    } else {
        plural(minutes, "minute")
    };
    if upcoming {
        format!("{title} starts in {length}")
    } else {
        format!("{title} started {length} ago")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(day: i8, hour: i8, minute: i8) -> Timestamp {
        jiff::civil::date(2026, 6, day)
            .at(hour, minute, 0, 0)
            .to_zoned(TimeZone::system())
            .unwrap()
            .timestamp()
    }

    fn event(id: &str, start: Timestamp, length: i64, reminders: &[i64]) -> Event {
        Event {
            id: id.into(),
            calendar_id: "cal".into(),
            title: format!("Event {id}"),
            location: String::new(),
            start: EventTime::At(start),
            end: EventTime::At(start + SignedDuration::from_mins(length)),
            url: None,
            join_url: None,
            reminders: reminders
                .iter()
                .map(|&minutes| Reminder {
                    minutes,
                    fired: false,
                })
                .collect(),
            status: Status::Future,
            known_ahead: false,
            missed: false,
        }
    }

    fn agenda(events: Vec<Event>) -> Agenda {
        Agenda {
            calendars: vec![Calendar {
                id: "cal".into(),
                name: "Work".into(),
                enabled: true,
                ..Default::default()
            }],
            events,
            snooze_until: None,
        }
    }

    fn window() -> Window {
        Window::starting_today(at(10, 8, 0), 31)
    }

    #[test]
    fn walks_through_every_status() {
        let mut e = event("a", at(10, 10, 0), 30, &[10]);
        assert_eq!(e.tick(at(10, 9, 49), 15), None);
        assert_eq!(e.status, Status::Future);
        assert_eq!(e.tick(at(10, 9, 50), 15), Some(Alert::Soon));
        assert_eq!(e.tick(at(10, 9, 51), 15), None, "alerts once");
        assert_eq!(e.tick(at(10, 10, 0), 15), Some(Alert::Now));
        assert_eq!(e.tick(at(10, 10, 29), 15), None);
        assert_eq!(e.tick(at(10, 10, 30), 15), None);
        assert_eq!(e.status, Status::Past);
    }

    #[test]
    fn soon_setting_only_applies_without_reminders() {
        let mut bare = event("a", at(10, 10, 0), 30, &[]);
        assert_eq!(bare.tick(at(10, 9, 44), 15), None);
        assert_eq!(bare.tick(at(10, 9, 45), 15), Some(Alert::Soon));
        let mut own = event("b", at(10, 10, 0), 30, &[5]);
        assert_eq!(own.tick(at(10, 9, 50), 15), None);
    }

    #[test]
    fn each_reminder_alerts() {
        let mut e = event("a", at(10, 10, 0), 30, &[60, 10]);
        assert_eq!(e.tick(at(10, 9, 0), 15), Some(Alert::Soon));
        assert_eq!(e.tick(at(10, 9, 30), 15), None);
        assert_eq!(e.tick(at(10, 9, 50), 15), Some(Alert::Soon));
    }

    #[test]
    fn zero_length_event_still_alerts() {
        let mut e = event("a", at(10, 10, 0), 0, &[]);
        e.tick(at(10, 9, 50), 15);
        assert_eq!(e.tick(at(10, 10, 0), 15), Some(Alert::Now));
        e.tick(at(10, 10, 1), 15);
        assert_eq!(e.status, Status::Past);
    }

    #[test]
    fn dismissed_stays_quiet_until_the_event_moves() {
        let start = at(10, 10, 0);
        let mut a = agenda(vec![event("a", start, 30, &[10])]);
        a.tick(at(10, 9, 50), 15, false);
        a.dismiss(&[("cal".into(), "a".into())]);
        assert!(a.visible().is_empty());
        assert!(a.tick(at(10, 10, 0), 15, false).is_empty());

        a.merge_events("cal", vec![event("a", start, 45, &[10])], window());
        assert_eq!(a.events[0].status, Status::Dismissed, "still the same time");

        a.merge_events("cal", vec![event("a", at(10, 14, 0), 30, &[10])], window());
        assert_eq!(a.visible().len(), 1, "moved, so it is back");
        assert_eq!(a.tick(at(10, 13, 50), 15, false).len(), 1);
    }

    #[test]
    fn refresh_does_not_repeat_alerts() {
        let start = at(10, 10, 0);
        let mut a = agenda(vec![event("a", start, 30, &[60, 10])]);
        assert_eq!(a.tick(at(10, 9, 5), 15, false).len(), 1);
        a.merge_events("cal", vec![event("a", start, 30, &[60, 10])], window());
        assert!(a.tick(at(10, 9, 6), 15, false).is_empty());
        // A reminder added later, already due, does alert.
        a.merge_events("cal", vec![event("a", start, 30, &[60, 55, 10])], window());
        assert_eq!(a.tick(at(10, 9, 7), 15, false).len(), 1);
    }

    #[test]
    fn merge_drops_deleted_and_stale_events() {
        let mut old_dismissed = event("dismissed", at(9, 10, 0), 30, &[]);
        old_dismissed.status = Status::Dismissed;
        let ancient = event("ancient", at(9, 10, 0) - days(40), 30, &[]);
        let mut a = agenda(vec![
            event("deleted", at(11, 10, 0), 30, &[]),
            event("deleted today", at(10, 7, 0), 30, &[]),
            event("yesterday", at(9, 10, 0), 30, &[]),
            old_dismissed,
            ancient,
        ]);
        a.merge_events("cal", vec![event("new", at(12, 9, 0), 30, &[])], window());
        let ids: Vec<_> = a.events.iter().map(|e| e.id.as_str()).collect();
        assert_eq!(ids, ["yesterday", "new"]);
    }

    #[test]
    fn late_download_for_a_disabled_calendar_is_ignored() {
        let mut a = agenda(vec![event("a", at(10, 10, 0), 30, &[])]);
        a.calendars[0].enabled = false;
        a.drop_orphans();
        a.merge_events("cal", vec![event("b", at(10, 11, 0), 30, &[])], window());
        assert!(a.events.iter().all(|e| e.id != "b"));
        assert!(a.visible().is_empty());
    }

    #[test]
    fn switching_a_calendar_off_and_on_keeps_dismissals_and_stays_quiet() {
        let mut a = agenda(vec![
            event("dismissed", at(10, 12, 0), 30, &[]),
            event("went by", at(10, 9, 0), 30, &[]),
        ]);
        a.tick(at(10, 8, 0), 15, false);
        a.dismiss(&[("cal".into(), "dismissed".into())]);
        a.calendars[0].enabled = false;
        a.drop_orphans();
        assert!(a.tick(at(10, 10, 0), 15, false).is_empty());
        a.calendars[0].enabled = true;
        assert!(a.tick(at(10, 11, 50), 15, false).is_empty());
        assert_eq!(a.visible().len(), 1);
    }

    #[test]
    fn an_event_slept_through_still_alerts() {
        let mut a = agenda(vec![event("a", at(10, 9, 30), 30, &[10])]);
        a.tick(at(10, 9, 0), 15, true);
        let alerts = a.tick(at(10, 11, 0), 15, true);
        assert_eq!(alerts[0].0, Alert::Missed);
        assert!(a.tick(at(10, 11, 1), 15, true).is_empty(), "alerts once");
        assert_eq!(a.visible().len(), 1, "not dismissed before it was seen");
    }

    #[test]
    fn events_first_downloaded_after_they_ended_are_silent() {
        let mut a = agenda(vec![event("a", at(10, 9, 30), 30, &[10])]);
        assert!(a.tick(at(10, 11, 0), 15, false).is_empty());
    }

    #[test]
    fn the_copy_that_alerted_is_the_one_shown() {
        // The first copy sorts first by ID but has a later reminder.
        let one = event("a", at(10, 10, 0), 30, &[10]);
        let mut two = event("a", at(10, 10, 0), 30, &[]);
        two.id = "b".into();
        let mut a = agenda(vec![one, two]);
        assert_eq!(a.tick(at(10, 9, 45), 15, false).len(), 1);
        assert_eq!(a.visible().len(), 1);
        assert!(a.has_active());
    }

    #[test]
    fn copies_on_two_calendars_count_as_one() {
        let one = event("a", at(10, 10, 0), 30, &[10]);
        let mut two = one.clone();
        two.calendar_id = "other".into();
        let mut a = agenda(vec![one, two]);
        assert_eq!(a.visible().len(), 1);
        assert_eq!(a.tick(at(10, 9, 50), 15, false).len(), 1);
        a.dismiss(&[("cal".into(), "a".into())]);
        assert!(a.visible().is_empty(), "the copy must not pop up instead");
    }

    #[test]
    fn past_events_can_dismiss_themselves() {
        let mut a = agenda(vec![event("a", at(10, 7, 0), 30, &[])]);
        a.tick(at(10, 8, 0), 15, true);
        assert!(a.visible().is_empty());
    }

    #[test]
    fn calendar_choices_survive_a_refresh() {
        let mut a = agenda(vec![]);
        a.calendars[0].custom_name = Some("Mine".into());
        a.calendars[0].enabled = false;
        a.calendars.push(Calendar {
            id: "manual".into(),
            manual: true,
            enabled: true,
            ..Default::default()
        });
        a.calendars.push(Calendar {
            id: "gone".into(),
            ..Default::default()
        });
        a.merge_calendars(vec![
            Calendar {
                id: "cal".into(),
                name: "Work (renamed)".into(),
                enabled: true,
                ..Default::default()
            },
            Calendar {
                id: "new".into(),
                enabled: true,
                ..Default::default()
            },
        ]);
        let ids: Vec<_> = a.calendars.iter().map(|c| c.id.as_str()).collect();
        assert_eq!(ids, ["cal", "new", "manual"]);
        assert_eq!(a.calendars[0].display_name(), "Mine");
        assert!(!a.calendars[0].enabled);
    }

    #[test]
    fn all_day_events_sort_first_and_use_local_days() {
        let mut all_day = event("z", at(10, 0, 0), 0, &[]);
        let date = jiff::civil::date(2026, 6, 10);
        all_day.start = EventTime::Date(date);
        all_day.end = EventTime::Date(date.tomorrow().unwrap());
        let a = agenda(vec![event("a", at(10, 0, 0), 30, &[]), all_day.clone()]);
        assert_eq!(a.visible()[0].id, "z");
        assert_eq!(all_day.tick(at(10, 23, 59), 15), Some(Alert::Now));
        all_day.tick(at(11, 0, 0), 15);
        assert_eq!(all_day.status, Status::Past);
    }

    #[test]
    fn speech() {
        let now = at(10, 10, 0);
        let say = |offset| {
            spoken(
                &event("a", now + SignedDuration::from_mins(offset), 30, &[]),
                now,
            )
        };
        assert_eq!(say(0), "Event a starts now");
        assert_eq!(say(1), "Event a starts in 1 minute");
        assert_eq!(say(-12), "Event a started 12 minutes ago");
        assert_eq!(say(178), "Event a starts in 3 hours");
        assert_eq!(say(90), "Event a starts in 1 hour, 30 minutes");
        assert_eq!(say(1440), "Event a starts in 1 day");
    }
}
