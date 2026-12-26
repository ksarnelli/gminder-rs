//! Carries choices over from the original GMinder on first sign-in: which calendars were on,
//! their names, and what was already dismissed. Reads its file and never changes it.

use crate::model::{Agenda, Status};
use std::collections::{HashMap, HashSet};

const DISMISSED: &str = "4";

#[derive(Default)]
pub struct Legacy {
    calendars: HashMap<String, (String, bool)>,
    dismissed: HashSet<(String, String)>,
}

impl Legacy {
    pub fn load() -> Option<Self> {
        let path = std::path::Path::new(&std::env::var_os("APPDATA")?)
            .join("GMinder")
            .join("calendar.xml");
        Self::parse(&decode(&std::fs::read(path).ok()?)?)
    }

    fn parse(xml: &str) -> Option<Self> {
        // roxmltree refuses DTDs by default, which rules out entity tricks.
        let document = roxmltree::Document::parse(xml).ok()?;
        let mut legacy = Self::default();
        for calendar in document
            .descendants()
            .filter(|n| n.has_tag_name("Calendar"))
        {
            let Some(id) = calendar.attribute("Url") else {
                continue;
            };
            legacy.calendars.insert(
                id.into(),
                (
                    calendar.attribute("Name").unwrap_or_default().into(),
                    calendar.attribute("Enabled") == Some("True"),
                ),
            );
            for event in calendar
                .children()
                .filter(|n| n.has_tag_name("Event") && n.attribute("Status") == Some(DISMISSED))
            {
                if let Some(event_id) = event.attribute("Id") {
                    legacy.dismissed.insert((id.into(), event_id.into()));
                }
            }
        }
        Some(legacy)
    }

    pub fn apply_calendars(&self, agenda: &mut Agenda) {
        for calendar in &mut agenda.calendars {
            if let Some((name, enabled)) = self.calendars.get(&calendar.id) {
                calendar.enabled = *enabled;
                if !name.is_empty() && *name != calendar.name {
                    calendar.custom_name = Some(name.clone());
                }
            }
        }
    }

    pub fn apply_dismissed(&self, agenda: &mut Agenda, calendar_id: &str) {
        let events = agenda.events.iter_mut();
        for event in events.filter(|e| e.calendar_id == calendar_id) {
            let key = (event.calendar_id.clone(), event.id.clone());
            if self.dismissed.contains(&key) {
                event.status = Status::Dismissed;
            }
        }
    }
}

/// The old app wrote UTF-16 with a byte order mark.
fn decode(bytes: &[u8]) -> Option<String> {
    match bytes {
        [0xff, 0xfe, rest @ ..] => {
            let (pairs, _) = rest.as_chunks::<2>();
            let units: Vec<u16> = pairs.iter().map(|&pair| u16::from_le_bytes(pair)).collect();
            String::from_utf16(&units).ok()
        }
        _ => String::from_utf8(bytes.to_vec()).ok(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Calendar;

    #[test]
    fn reads_the_old_format() {
        let xml = r#"<?xml version="1.0" encoding="utf-16"?><ArrayOfCalendar>
            <Calendar Name="Mine" Url="a@b" Enabled="True" Color="-1">
              <Event Id="e1" Title="x" Status="4"><Reminder Days="0" Done="True" /></Event>
              <Event Id="e2" Title="y" Status="0" />
              <DefaultReminder Method="popup" Minutes="10" />
            </Calendar>
            <Calendar Name="Off" Url="c@d" Enabled="False" Color="-1" />
          </ArrayOfCalendar>"#;
        let bytes: Vec<u8> = std::iter::once(0xfeff)
            .chain(xml.encode_utf16())
            .flat_map(u16::to_le_bytes)
            .collect();
        let legacy = Legacy::parse(&decode(&bytes).unwrap()).unwrap();
        assert_eq!(legacy.dismissed.len(), 1);

        let mut agenda = Agenda {
            calendars: vec![
                Calendar {
                    id: "a@b".into(),
                    name: "Google name".into(),
                    ..Default::default()
                },
                Calendar {
                    id: "c@d".into(),
                    name: "Off".into(),
                    enabled: true,
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        legacy.apply_calendars(&mut agenda);
        assert_eq!(agenda.calendars[0].custom_name.as_deref(), Some("Mine"));
        assert!(agenda.calendars[0].enabled);
        assert_eq!(agenda.calendars[1].custom_name, None);
        assert!(!agenda.calendars[1].enabled);
    }

    /// Checks the real file on a machine that has one: `cargo test -- --ignored real_file`.
    #[test]
    #[ignore = "needs the original app's data"]
    fn real_file() {
        let legacy = Legacy::load().expect("the old file should load");
        println!(
            "{} calendars, {} dismissed events",
            legacy.calendars.len(),
            legacy.dismissed.len()
        );
        assert!(!legacy.calendars.is_empty());
    }
}
