//! GMinder: Outlook-style desktop reminders for Google Calendar.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod commands;
mod demo;
mod google;
mod legacy;
mod model;
mod sound;
mod store;
mod windows;

use crate::app::App;
use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Manager, RunEvent};

fn main() {
    let (app, woken) = App::new();
    let mut builder = tauri::Builder::default();
    if !app::DEMO {
        // Has to be the first plugin. Starting GMinder again brings up the running one.
        builder = builder.plugin(tauri_plugin_single_instance::init(|handle, _, _| {
            windows::show_main(handle, true);
        }));
    }
    builder
        .manage(app)
        .invoke_handler(tauri::generate_handler![
            commands::snapshot,
            commands::ui_ready,
            commands::dismiss,
            commands::snooze,
            commands::open_event,
            commands::refresh,
            commands::clear_events,
            commands::quick_add,
            commands::open_window,
            commands::close_window,
            commands::composed,
            commands::get_settings,
            commands::save_settings,
            commands::get_account,
            commands::import_client,
            commands::open_setup_page,
            commands::sign_in,
            commands::cancel_sign_in,
            commands::sign_out,
            commands::update_calendar,
            commands::add_calendar,
            commands::remove_calendar,
            commands::list_sounds,
            commands::pick_sound,
            commands::test_sound,
            commands::list_voices,
            commands::test_voice,
        ])
        .setup(move |app| {
            let handle = app.handle().clone();
            build_tray(&handle)?;
            let (signed_in, waiting) = {
                let app = handle.state::<App>();
                let state = app.state();
                let agenda = &state.agenda;
                (
                    state.token.is_some(),
                    agenda.snooze_until.is_none() && agenda.has_active(),
                )
            };
            if !signed_in {
                windows::show_settings(&handle);
            } else if !std::env::args().any(|a| a == windows::autostart::FLAG) {
                windows::show_main(&handle, true);
            } else if waiting {
                // Reminders that were still up when the PC went down.
                windows::show_main(&handle, false);
            }
            app::run_clock(handle, woken);
            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("GMinder could not start")
        .run(|_, event| {
            // Closing the last window leaves GMinder in the tray. A real exit has a code.
            if let RunEvent::ExitRequested {
                api, code: None, ..
            } = event
            {
                api.prevent_exit();
            }
        });
}

fn build_tray(handle: &AppHandle) -> tauri::Result<()> {
    let item = |id: &str, text: &str| MenuItem::with_id(handle, id, text, true, None::<&str>);
    let line = || PredefinedMenuItem::separator(handle);
    let menu = Menu::with_items(
        handle,
        &[
            &item("open", "Open reminders")?,
            &item("add", "Add event")?,
            &item("refresh", "Refresh now")?,
            &line()?,
            &item("settings", "Settings")?,
            &line()?,
            &item("exit", "Exit")?,
        ],
    )?;
    let mut tray = TrayIconBuilder::with_id("tray")
        .tooltip("GMinder")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|handle, event| {
            let app = handle.state::<App>();
            match event.id().as_ref() {
                "open" => windows::show_main(handle, true),
                "add" => {
                    app.state().compose = true;
                    app::changed(handle);
                    windows::show_main(handle, true);
                }
                "refresh" => app.sync_soon(),
                "settings" => windows::show_settings(handle),
                "exit" => {
                    app.save_agenda();
                    handle.exit(0);
                }
                _ => {}
            }
        })
        .on_tray_icon_event(|tray, event| match event {
            TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                rect,
                ..
            } => windows::toggle_flyout(tray.app_handle(), rect),
            TrayIconEvent::DoubleClick {
                button: MouseButton::Left,
                ..
            } => windows::show_main(tray.app_handle(), true),
            _ => {}
        });
    if let Some(icon) = handle.default_window_icon() {
        tray = tray.icon(icon.clone());
    }
    tray.build(handle)?;
    Ok(())
}
