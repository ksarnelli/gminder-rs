//! Opening and placing windows, and other things that need the Windows shell.
//!
//! Windows are created when needed and destroyed when closed, so an idle GMinder keeps no
//! browser engine in memory. Creating one from an event handler or command would deadlock,
//! so that always happens on a thread of its own.

use crate::app::{App, DEMO};
use crate::google;
use crate::store::{Bounds, Theme};
use ::windows::Win32::UI::Shell::ShellExecuteW;
use ::windows::Win32::UI::WindowsAndMessaging::{
    HWND_NOTOPMOST, HWND_TOP, HWND_TOPMOST, SW_SHOWNOACTIVATE, SW_SHOWNORMAL, SWP_NOACTIVATE,
    SWP_NOMOVE, SWP_NOSIZE, SetWindowPos, ShowWindow,
};
use ::windows::core::{HSTRING, w};
use std::sync::Mutex;
use std::time::{Duration, Instant};
use tauri::{
    AppHandle, Manager, PhysicalPosition, PhysicalSize, Rect, UserAttentionType, WebviewUrl,
    WebviewWindow, WebviewWindowBuilder, WindowEvent,
};

const FLYOUT_SIZE: (f64, f64) = (340.0, 420.0);
const FLYOUT_GAP: i32 = 12;

/// If a page hasn't reported in by then, show its window anyway: a bare window still beats a
/// missed reminder.
const SHOW_ANYWAY: Duration = Duration::from_secs(3);

/// How long a window that's closing may still be found.
const CLOSING_TIME: Duration = Duration::from_millis(300);

/// Held while looking for or creating a window, so that two requests can't both create it.
static CREATING: Mutex<()> = Mutex::new(());
static FLYOUT_CLOSED: Mutex<Option<Instant>> = Mutex::new(None);

/// Windows still waiting for their page, and whether they should take the focus.
static PENDING: Mutex<Vec<(String, bool)>> = Mutex::new(Vec::new());

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

fn theme(theme: Theme) -> Option<tauri::Theme> {
    match theme {
        Theme::System => None,
        Theme::Light => Some(tauri::Theme::Light),
        Theme::Dark => Some(tauri::Theme::Dark),
    }
}

/// Opens a window, or brings it up if it's already there.
fn open<F>(handle: &AppHandle, label: &'static str, focus: bool, build: F)
where
    F: Fn(&AppHandle) -> tauri::Result<WebviewWindow> + Send + 'static,
{
    let handle = handle.clone();
    std::thread::spawn(move || {
        let mut creating = lock(&CREATING);
        while let Some(window) = handle.get_webview_window(label) {
            let waiting = lock(&PENDING)
                .iter_mut()
                .find(|(l, _)| l == label)
                .map(|entry| entry.1 |= focus)
                .is_some();
            if !waiting {
                reveal(&window, focus);
            }
            drop(creating);
            // It may have been about to close, and an alert must not go down with it.
            std::thread::sleep(CLOSING_TIME);
            if handle.get_webview_window(label).is_some() {
                return;
            }
            creating = lock(&CREATING);
        }
        lock(&PENDING).push((label.into(), focus));
        if let Err(e) = build(&handle) {
            lock(&PENDING).retain(|(l, _)| l != label);
            eprintln!("could not open {label}: {e}");
            return;
        }
        drop(creating);
        std::thread::sleep(SHOW_ANYWAY);
        ready(&handle, label);
    });
}

/// Shows a window whose page has drawn itself.
pub fn ready(handle: &AppHandle, label: &str) {
    let focus = {
        let mut pending = lock(&PENDING);
        let Some(index) = pending.iter().position(|(l, _)| l == label) else {
            return;
        };
        pending.swap_remove(index).1
    };
    if let Some(window) = handle.get_webview_window(label) {
        reveal(&window, focus);
    }
}

fn reveal(window: &WebviewWindow, focus: bool) {
    if focus {
        let _ = window.unminimize();
        let _ = window.show();
        let _ = window.set_focus();
        return;
    }
    // An alert must not take the keyboard away: whatever the user was typing would land on
    // Snooze or Dismiss.
    if let Ok(hwnd) = window.hwnd() {
        // SAFETY: plain calls on a window handle; a stale one only makes them fail.
        unsafe {
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            let _ = SetWindowPos(
                hwnd,
                Some(HWND_TOP),
                0,
                0,
                0,
                0,
                SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE,
            );
        }
    }
    let _ = window.request_user_attention(Some(UserAttentionType::Informational));
}

pub fn show_main(handle: &AppHandle, focus: bool) {
    open(handle, "main", focus, |handle| {
        let settings = handle.state::<App>().state().settings.clone();
        let window = WebviewWindowBuilder::new(handle, "main", WebviewUrl::App("main.html".into()))
            .title("GMinder")
            .inner_size(440.0, 600.0)
            .min_inner_size(380.0, 420.0)
            .visible(false)
            .focused(false)
            .always_on_top(settings.on_top)
            .theme(theme(settings.theme))
            .build()?;
        match settings.main_bounds {
            Some(bounds) if is_on_screen(&window, bounds) => {
                // Position first: moving to a monitor with another scale changes the size.
                window.set_position(PhysicalPosition::new(bounds.x, bounds.y))?;
                window.set_size(PhysicalSize::new(bounds.width, bounds.height))?;
            }
            _ => window.center()?,
        }
        let handle = handle.clone();
        let this = window.clone();
        window.on_window_event(move |event| {
            if matches!(event, WindowEvent::CloseRequested { .. }) {
                remember_bounds(&handle, &this);
            }
        });
        Ok(window)
    });
}

pub fn show_settings(handle: &AppHandle) {
    open(handle, "settings", true, |handle| {
        let settings = handle.state::<App>().state().settings.clone();
        WebviewWindowBuilder::new(handle, "settings", WebviewUrl::App("settings.html".into()))
            .title("GMinder settings")
            .inner_size(720.0, 640.0)
            .min_inner_size(560.0, 440.0)
            .center()
            .visible(false)
            .always_on_top(settings.on_top)
            .theme(theme(settings.theme))
            .build()
    });
}

/// Opens the small agenda next to the tray icon, or closes it if it's open.
pub fn toggle_flyout(handle: &AppHandle, icon: Rect) {
    if let Some(window) = handle.get_webview_window("flyout") {
        let _ = window.close();
        return;
    }
    // Clicking the icon first takes the focus from an open flyout, which closes it. Without
    // this check the same click would then open it again.
    if lock(&FLYOUT_CLOSED).is_some_and(|at| at.elapsed() < Duration::from_millis(400)) {
        return;
    }
    open(handle, "flyout", true, move |handle| {
        let settings = handle.state::<App>().state().settings.clone();
        let window =
            WebviewWindowBuilder::new(handle, "flyout", WebviewUrl::App("flyout.html".into()))
                .title("GMinder agenda")
                .inner_size(FLYOUT_SIZE.0, FLYOUT_SIZE.1)
                .decorations(false)
                .resizable(false)
                .skip_taskbar(true)
                .always_on_top(true)
                .visible(false)
                .theme(theme(settings.theme))
                .shadow(true)
                .build()?;
        place_flyout(&window, icon)?;
        let this = window.clone();
        window.on_window_event(move |event| match event {
            // The focus also moves about while the window is still being created.
            WindowEvent::Focused(false) if this.is_visible().unwrap_or(true) => {
                let _ = this.close();
            }
            WindowEvent::Destroyed => *lock(&FLYOUT_CLOSED) = Some(Instant::now()),
            _ => {}
        });
        Ok(window)
    });
}

fn place_flyout(window: &WebviewWindow, icon: Rect) -> tauri::Result<()> {
    let at: PhysicalPosition<f64> = icon.position.to_physical(1.0);
    let icon_size: PhysicalSize<f64> = icon.size.to_physical(1.0);
    let (x, y) = (at.x + icon_size.width / 2.0, at.y);
    let Some(monitor) = window
        .monitor_from_point(x, y)?
        .or(window.primary_monitor()?)
    else {
        return Ok(());
    };
    let scale = monitor.scale_factor();
    let width = (FLYOUT_SIZE.0 * scale) as i32;
    let height = (FLYOUT_SIZE.1 * scale) as i32;
    let area = monitor.work_area();
    let (left, top) = (area.position.x, area.position.y);
    let right = left + area.size.width as i32;
    let bottom = top + area.size.height as i32;
    // Centered over the icon, then pushed inside the work area. That puts it beside the
    // taskbar whichever edge the taskbar is on.
    let clamp = |wanted: i32, low: i32, high: i32| wanted.min(high).max(low);
    window.set_position(PhysicalPosition::new(
        clamp(
            x as i32 - width / 2,
            left + FLYOUT_GAP,
            right - width - FLYOUT_GAP,
        ),
        clamp(
            y as i32 - height,
            top + FLYOUT_GAP,
            bottom - height - FLYOUT_GAP,
        ),
    ))
}

/// Whether enough of the title bar would be on a monitor to grab it.
fn is_on_screen(window: &WebviewWindow, bounds: Bounds) -> bool {
    let (x, y) = (bounds.x + bounds.width as i32 / 2, bounds.y + 15);
    window.available_monitors().is_ok_and(|monitors| {
        monitors.iter().any(|m| {
            let (at, size) = (m.position(), m.size());
            (at.x..at.x + size.width as i32).contains(&x)
                && (at.y..at.y + size.height as i32).contains(&y)
        })
    })
}

fn remember_bounds(handle: &AppHandle, window: &WebviewWindow) {
    if window.is_minimized().unwrap_or(true) || window.is_maximized().unwrap_or(true) {
        return;
    }
    let (Ok(at), Ok(size)) = (window.outer_position(), window.inner_size()) else {
        return;
    };
    let bounds = Some(Bounds {
        x: at.x,
        y: at.y,
        width: size.width,
        height: size.height,
    });
    let app = handle.state::<App>();
    let moved = {
        let mut state = app.state();
        std::mem::replace(&mut state.settings.main_bounds, bounds) != bounds
    };
    if moved {
        app.save_settings();
    }
}

pub fn close(handle: &AppHandle, label: &str) {
    if let Some(window) = handle.get_webview_window(label) {
        let _ = window.close();
    }
}

pub fn set_on_top(handle: &AppHandle, on_top: bool) {
    for label in ["main", "settings"] {
        if let Some(window) = handle.get_webview_window(label) {
            // Not through Tauri: it doesn't know about windows `reveal` showed without focus,
            // and would hide them.
            if let Ok(hwnd) = window.hwnd() {
                let place = if on_top { HWND_TOPMOST } else { HWND_NOTOPMOST };
                let flags = SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE;
                // SAFETY: as in `reveal`.
                let _ = unsafe { SetWindowPos(hwnd, Some(place), 0, 0, 0, 0, flags) };
            }
        }
    }
}

pub fn set_theme(handle: &AppHandle, choice: Theme) {
    for window in handle.webview_windows().values() {
        let _ = window.set_theme(theme(choice));
    }
}

/// Opens a secure web page in the default browser. Everything else is refused.
pub fn open_link(link: &str) -> Result<(), String> {
    let link = google::web_link(link).ok_or("That link isn't a secure web page.")?;
    if DEMO {
        println!("would open {link}");
        return Ok(());
    }
    // SAFETY: the strings outlive the call. The link was just checked to be https.
    let result = unsafe {
        ShellExecuteW(
            None,
            w!("open"),
            &HSTRING::from(link),
            None,
            None,
            SW_SHOWNORMAL,
        )
    };
    // Anything up to 32 is an error code.
    if result.0 as usize > 32 {
        Ok(())
    } else {
        Err("Windows couldn't open the browser.".into())
    }
}

/// The user's Windows accent color, as shades that suit a light and a dark background.
pub fn accent() -> Option<(String, String)> {
    use ::windows::UI::ViewManagement::{UIColorType, UISettings};
    let settings = UISettings::new().ok()?;
    let shade = |kind| {
        let c = settings.GetColorValue(kind).ok()?;
        Some(format!("#{:02x}{:02x}{:02x}", c.R, c.G, c.B))
    };
    Some((
        shade(UIColorType::AccentDark1)?,
        shade(UIColorType::AccentLight2)?,
    ))
}

pub mod autostart {
    use super::DEMO;
    use winreg::RegKey;
    use winreg::enums::HKEY_CURRENT_USER;

    const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
    /// Not "GMinder", which belongs to the original app.
    const NAME: &str = "GMinder 2";
    pub const FLAG: &str = "--autostart";

    fn command() -> Result<String, String> {
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        // The quotes matter: without them, "C:\Program Files\..." could run "C:\Program.exe".
        Ok(format!("\"{}\" {FLAG}", exe.display()))
    }

    pub fn is_on() -> bool {
        !DEMO
            && RegKey::predef(HKEY_CURRENT_USER)
                .open_subkey(RUN)
                .and_then(|key| key.get_value::<String, _>(NAME))
                .is_ok_and(|value| command().is_ok_and(|c| c == value))
    }

    pub fn set(on: bool) -> Result<(), String> {
        if DEMO || (on && is_on()) {
            return Ok(());
        }
        let (key, _) = RegKey::predef(HKEY_CURRENT_USER)
            .create_subkey(RUN)
            .map_err(|e| e.to_string())?;
        if on {
            key.set_value(NAME, &command()?).map_err(|e| e.to_string())
        } else {
            // Even if it names another path, left from before the exe was moved.
            match key.delete_value(NAME) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.to_string()),
                _ => Ok(()),
            }
        }
    }
}
