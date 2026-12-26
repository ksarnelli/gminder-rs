//! Saved state. Everything except plain preferences is encrypted with DPAPI, so the files are
//! useless on another PC or to another Windows user.

use crate::model::Rules;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::{fs, io, io::Write, path::PathBuf};
use windows::Win32::Foundation::{HLOCAL, LocalFree};
use windows::Win32::Security::Cryptography::{
    CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
};
use windows::core::PCWSTR;

pub type Result<T> = std::result::Result<T, String>;

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(default)]
pub struct Settings {
    pub theme: Theme,
    pub on_top: bool,
    pub refresh_minutes: u32,
    pub load_days: u32,
    /// Used for events that have no pop-up reminder of their own.
    pub soon_minutes: u32,
    pub soon: AlertSettings,
    pub now: AlertSettings,
    pub dismiss_past: bool,
    /// Whether these alert at all; they're listed either way.
    pub alert_declined: bool,
    pub alert_working_location: bool,
    pub alert_all_day: bool,
    /// A .wav file; empty means the Windows notification sound.
    pub sound: String,
    /// The ID of a speech voice; empty means the Windows default.
    pub voice: String,
    pub snooze_minutes: u32,
    pub last_quick_add: String,
    pub main_bounds: Option<Bounds>,
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug, Default)]
#[serde(rename_all = "snake_case")]
pub enum Theme {
    #[default]
    System,
    Light,
    Dark,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct AlertSettings {
    pub popup: bool,
    pub sound: bool,
    pub speak: bool,
    pub color: String,
}

/// Physical pixels.
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Debug)]
pub struct Bounds {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

impl Default for Settings {
    fn default() -> Self {
        let alert = |color: &str| AlertSettings {
            popup: true,
            sound: true,
            speak: false,
            color: color.into(),
        };
        Self {
            theme: Theme::System,
            on_top: true,
            refresh_minutes: 10,
            load_days: 31,
            soon_minutes: 15,
            soon: alert("#e8a317"),
            now: alert("#e5534b"),
            dismiss_past: false,
            alert_declined: false,
            alert_working_location: false,
            alert_all_day: false,
            sound: String::new(),
            voice: String::new(),
            snooze_minutes: 5,
            last_quick_add: String::new(),
            main_bounds: None,
        }
    }
}

impl Settings {
    pub fn rules(&self) -> Rules {
        Rules {
            soon_minutes: self.soon_minutes.into(),
            dismiss_past: self.dismiss_past,
            declined: self.alert_declined,
            working_location: self.alert_working_location,
            all_day: self.alert_all_day,
        }
    }

    /// Pulls every value into its valid range. Settings come from a file and from the UI.
    pub fn sanitized(mut self) -> Self {
        self.refresh_minutes = self.refresh_minutes.clamp(1, 1440);
        self.load_days = self.load_days.clamp(1, 365);
        self.soon_minutes = self.soon_minutes.clamp(1, 1440);
        self.snooze_minutes = self.snooze_minutes.clamp(1, 1440);
        let defaults = Self::default();
        if !is_color(&self.soon.color) {
            self.soon.color = defaults.soon.color;
        }
        if !is_color(&self.now.color) {
            self.now.color = defaults.now.color;
        }
        if !self.sound.is_empty() && !crate::sound::is_playable(&self.sound) {
            self.sound.clear();
        }
        self
    }
}

pub fn is_color(text: &str) -> bool {
    text.len() == 7 && text.starts_with('#') && text[1..].bytes().all(|b| b.is_ascii_hexdigit())
}

/// The user's own OAuth client, from Google Cloud.
#[derive(Serialize, Deserialize, Clone)]
pub struct Client {
    pub id: String,
    pub secret: String,
}

fn dir() -> Result<PathBuf> {
    let base = std::env::var_os("LOCALAPPDATA").ok_or("LOCALAPPDATA is not set")?;
    Ok(PathBuf::from(base).join("io.github.ksarnelli.gminder"))
}

fn path(name: &str) -> Result<PathBuf> {
    let dir = dir()?;
    fs::create_dir_all(&dir).map_err(|e| format!("Can't create {}: {e}", dir.display()))?;
    Ok(dir.join(name))
}

/// Writes to a temporary file first, so a crash can't leave a half-written one.
fn write(name: &str, bytes: &[u8]) -> Result<()> {
    let target = path(name)?;
    let temp = target.with_extension("tmp");
    fs::File::create(&temp)
        .and_then(|mut file| {
            file.write_all(bytes)?;
            // Without this, a power cut could leave the renamed file empty.
            file.sync_all()
        })
        .and_then(|()| fs::rename(&temp, &target))
        .map_err(|e| format!("Can't save {name}: {e}"))
}

fn read(name: &str) -> Result<Option<Vec<u8>>> {
    let path = path(name)?;
    let mut result = fs::read(&path);
    // Antivirus and backup tools lock files for a moment.
    for _ in 0..10 {
        match &result {
            Err(e) if e.kind() != io::ErrorKind::NotFound => {
                std::thread::sleep(std::time::Duration::from_millis(150));
                result = fs::read(&path);
            }
            _ => break,
        }
    }
    match result {
        Ok(bytes) => Ok(Some(bytes)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("Can't read {name}: {e}")),
    }
}

/// Keeps a file we can't make sense of, which the next save would otherwise replace.
fn set_aside(name: &str) {
    if let Ok(path) = path(name) {
        let _ = fs::rename(&path, path.with_extension("bad"));
    }
}

pub fn delete(name: &str) -> Result<()> {
    match fs::remove_file(path(name)?) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(format!("Can't delete {name}: {e}")),
        _ => Ok(()),
    }
}

/// The saved settings, or the defaults and what went wrong.
pub fn load_settings() -> (Settings, Option<String>) {
    let result = read("settings.json").and_then(|bytes| match bytes {
        Some(bytes) => serde_json::from_slice::<Settings>(&bytes).map_err(|e| {
            set_aside("settings.json");
            format!("The settings were damaged and have been set aside: {e}")
        }),
        None => Ok(Settings::default()),
    });
    match result {
        Ok(settings) => (settings.sanitized(), None),
        Err(e) => (Settings::default(), Some(e)),
    }
}

pub fn save_settings(settings: &Settings) -> Result<()> {
    let json = serde_json::to_vec_pretty(settings).map_err(|e| e.to_string())?;
    write("settings.json", &json)
}

pub fn load_secret<T: DeserializeOwned>(name: &str) -> Result<Option<T>> {
    let Some(sealed) = read(name)? else {
        return Ok(None);
    };
    unprotect(&sealed)
        .and_then(|json| serde_json::from_slice(&json).map_err(|e| e.to_string()))
        .map(Some)
        .map_err(|e| {
            set_aside(name);
            format!("{name} was damaged and has been set aside: {e}")
        })
}

pub fn save_secret<T: Serialize>(name: &str, value: &T) -> Result<()> {
    let json = serde_json::to_vec(value).map_err(|e| e.to_string())?;
    write(name, &protect(&json)?)
}

fn blob(bytes: &[u8]) -> Result<CRYPT_INTEGER_BLOB> {
    Ok(CRYPT_INTEGER_BLOB {
        cbData: bytes.len().try_into().map_err(|_| "Too much data")?,
        pbData: bytes.as_ptr().cast_mut(),
    })
}

/// Copies the buffer DPAPI allocated and frees it.
///
/// # Safety
/// `out` must have been filled in by a successful DPAPI call and not used again.
unsafe fn take(out: CRYPT_INTEGER_BLOB) -> Vec<u8> {
    unsafe {
        let bytes = std::slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec();
        LocalFree(Some(HLOCAL(out.pbData.cast())));
        bytes
    }
}

fn protect(plain: &[u8]) -> Result<Vec<u8>> {
    let input = blob(plain)?;
    let mut out = CRYPT_INTEGER_BLOB::default();
    // SAFETY: `input` points at `plain`, which outlives the call and is only read.
    unsafe {
        CryptProtectData(
            &input,
            PCWSTR::null(),
            None,
            None,
            None,
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut out,
        )
        .map_err(|e| format!("Windows couldn't encrypt the data: {e}"))?;
        Ok(take(out))
    }
}

fn unprotect(sealed: &[u8]) -> Result<Vec<u8>> {
    let input = blob(sealed)?;
    let mut out = CRYPT_INTEGER_BLOB::default();
    // SAFETY: as in `protect`.
    unsafe {
        CryptUnprotectData(
            &input,
            None,
            None,
            None,
            None,
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut out,
        )
        .map_err(|e| format!("Windows couldn't decrypt the data: {e}"))?;
        Ok(take(out))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dpapi_round_trip() {
        let sealed = protect(b"refresh token").unwrap();
        assert!(!sealed.windows(7).any(|w| w == b"refresh"));
        assert_eq!(unprotect(&sealed).unwrap(), b"refresh token");
        let mut tampered = sealed;
        *tampered.last_mut().unwrap() ^= 1;
        assert!(unprotect(&tampered).is_err());
    }

    #[test]
    fn settings_are_kept_in_range() {
        let wild: Settings = serde_json::from_str(
            r##"{"refresh_minutes":0,"load_days":99999,"sound":"\\\\evil\\share\\a.wav",
                "soon":{"popup":true,"sound":true,"speak":false,"color":"red;}"}}"##,
        )
        .unwrap();
        let s = wild.sanitized();
        assert_eq!((s.refresh_minutes, s.load_days), (1, 365));
        assert_eq!(s.soon.color, Settings::default().soon.color);
        assert_eq!(s.sound, "", "network paths would leak the user's NTLM hash");
    }
}
