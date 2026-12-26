//! Made-up data for `--features demo`, to work on the UI without an account.

use crate::app::State;
use crate::model::{Agenda, Calendar, Event, EventTime, Reminder, Status};
use jiff::{SignedDuration, Timestamp};

pub fn state() -> State {
    let now = Timestamp::now();
    let calendar = |id: &str, name: &str, color: &str, enabled, writable| Calendar {
        id: id.into(),
        name: name.into(),
        color: color.into(),
        enabled,
        writable,
        ..Default::default()
    };
    let timed = |id: &str, cal: &str, title: &str, place: &str, start: Timestamp, length| {
        let google = "https://calendar.google.com/calendar/r".to_owned();
        Event {
            id: id.into(),
            calendar_id: cal.into(),
            title: title.into(),
            location: place.into(),
            start: EventTime::At(start),
            end: EventTime::At(start + SignedDuration::from_mins(length)),
            url: Some(google),
            join_url: (place == "Google Meet").then(|| "https://meet.google.com/demo".into()),
            reminders: vec![Reminder {
                minutes: 10,
                fired: false,
            }],
            own_reminders: false,
            declined: false,
            working_location: false,
            quiet: false,
            status: Status::Future,
            known_ahead: false,
            missed: false,
        }
    };
    let day = |days: i64, hour: i64| {
        let date = crate::model::local_date(now) + SignedDuration::from_hours(24 * days);
        crate::model::local_midnight(date) + SignedDuration::from_hours(hour)
    };
    let mut birthday = timed("5", "family", "Sam's birthday", "", day(1, 0), 0);
    let tomorrow = crate::model::local_date(now) + SignedDuration::from_hours(24);
    birthday.start = EventTime::Date(tomorrow);
    birthday.end = EventTime::Date(tomorrow + SignedDuration::from_hours(24));

    let mut settings = crate::store::Settings::default();
    settings.soon.sound = false;
    settings.now.sound = false;
    let mut office = timed("9", "work", "Office", "", now, 0);
    office.start = EventTime::Date(crate::model::local_date(now));
    office.end = birthday.start;
    office.working_location = true;
    let mut declined = timed(
        "10",
        "work",
        "Optional sync",
        "Room 2",
        now + SignedDuration::from_mins(5),
        30,
    );
    declined.declined = true;

    State {
        settings,
        token: Some("demo".into()),
        last_sync: Some(now),
        agenda: Agenda {
            calendars: vec![
                calendar("work", "Work", "#4285f4", true, true),
                calendar("family", "Family", "#0b8043", true, true),
                calendar("gym", "Training", "#f4511e", true, true),
                calendar(
                    "holidays",
                    "Holidays in United States",
                    "#8e24aa",
                    false,
                    false,
                ),
            ],
            events: vec![
                timed(
                    "0",
                    "work",
                    "Expense report due",
                    "",
                    now - SignedDuration::from_hours(3),
                    30,
                ),
                timed(
                    "1",
                    "work",
                    "Design review",
                    "Room 4B",
                    now - SignedDuration::from_mins(12),
                    60,
                ),
                timed(
                    "2",
                    "work",
                    "Standup",
                    "Google Meet",
                    now + SignedDuration::from_mins(8),
                    15,
                ),
                timed(
                    "3",
                    "gym",
                    "Climbing",
                    "The Boulder Hall, 12 Mill Street",
                    now + SignedDuration::from_mins(150),
                    90,
                ),
                birthday,
                office,
                declined,
                timed(
                    "6",
                    "work",
                    "Quarterly planning: goals, staffing and the budget for next year",
                    "Google Meet",
                    day(1, 10),
                    120,
                ),
                timed("7", "family", "Dentist", "Dr. Patel", day(3, 9), 45),
                timed(
                    "8",
                    "gym",
                    "Climbing",
                    "The Boulder Hall, 12 Mill Street",
                    day(7, 18),
                    90,
                ),
            ],
            snooze_until: None,
        },
        ..Default::default()
    }
}
