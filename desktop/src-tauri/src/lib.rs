//! OpenHiNotes Dictation: a tray app that records the microphone, has the
//! recording transcribed by an OpenHiNotes server (with a per-user API key),
//! and types the text into whatever application has the focus. It also
//! records meetings (what the computer plays and the microphone) and sends
//! them to the same server.

pub mod api;
pub mod audio;
mod badge;
mod commands;
pub mod config;
mod controller;
pub mod diag;
mod focus;
mod history;
mod hotkey;
pub mod inject;
pub mod meeting;
pub mod microphones;
mod tray;
mod unsent;
mod widget;

use tauri::{Manager, RunEvent, WindowEvent};

use config::WidgetStyle;
use controller::Controller;

pub fn run() {
    let app = tauri::Builder::default()
        // Starting the app a second time only brings the first one forward
        // (once the first one has finished starting)
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            if app.try_state::<Controller>().is_some() {
                tray::show_widget(app);
            }
        }))
        .plugin(
            tauri_plugin_global_shortcut::Builder::new()
                .with_handler(hotkey::on_event)
                .build(),
        )
        .plugin(tauri_plugin_autostart::Builder::new().build())
        .invoke_handler(tauri::generate_handler![
            commands::get_status,
            commands::toggle_dictation,
            commands::cancel_dictation,
            commands::retry_dictation,
            commands::pause_hotkey,
            commands::resume_hotkey,
            commands::copy_last_text,
            commands::erase_last_text,
            commands::correct_last_text,
            commands::open_settings,
            commands::settings_tab,
            commands::close_settings,
            commands::hide_widget,
            commands::move_widget,
            commands::widget_moved,
            commands::widget_fold,
            commands::widget_presence,
            commands::get_settings,
            commands::save_settings,
            commands::get_badge_look,
            commands::preview_badge,
            commands::forget_api_key,
            commands::test_connection,
            commands::microphones_overview,
            commands::set_microphones,
            commands::unsent_send,
            commands::unsent_discard,
            commands::open_folder,
            commands::meeting_status,
            commands::meeting_watch,
            commands::meeting_set_hotkey,
            commands::meeting_toggle,
            commands::meeting_devices,
            commands::meeting_use_device,
            commands::meeting_keep_audio,
            commands::meeting_send_again,
            commands::meeting_discard,
            commands::quit,
        ])
        .setup(|app| {
            let handle = app.handle().clone();
            let config_dir = app.path().app_config_dir()?;
            diag::start(&config_dir);
            app.manage(meeting::Meetings::new(&config_dir));
            app.manage(Controller::new(config_dir));

            tray::create(&handle)?;
            badge::setup(&handle);
            focus::start_tracking();

            let settings = handle.state::<Controller>().settings();
            let taken = hotkey::resume(&handle);
            diag!(
                "shortcuts: main [{}] ({:?}), second [{}], correct [{}], erase [{}], meeting [{}]; \
                 not obtained: {:?}; output {:?}, correction {:?}",
                settings.hotkey,
                settings.hotkey_mode,
                settings.second_hotkey,
                settings.correct_hotkey,
                settings.erase_hotkey,
                settings.meeting_hotkey,
                taken,
                settings.output,
                settings.correction,
            );
            if !taken.is_empty() {
                // Not fatal: the tray icon and the button still work. Shown in
                // the small window, where a click opens the settings.
                handle.state::<Controller>().report_error(format!(
                    "{} is taken by another app. Click to change it.",
                    taken.join(" and ")
                ));
            }

            widget::layout(&handle);
            // Set to come up for the tray icon, it waits for the mouse
            if settings.show_at_startup && settings.widget_style != WidgetStyle::Hover {
                tray::show_widget(&handle);
            }
            controller::publish(&handle);
            // Recordings an earlier run could not send
            meeting::send_next(&handle);

            // First run: there is nothing to dictate to yet
            if !handle.state::<Controller>().status().configured {
                tray::open_settings(&handle, Some("server"));
            }
            Ok(())
        })
        .on_window_event(|window, event| {
            // Closing the small window (Alt+F4, taskbar) only hides it: the
            // app lives in the tray until "Quit"
            if window.label() == tray::WIDGET {
                if let WindowEvent::CloseRequested { api, .. } = event {
                    api.prevent_close();
                    tray::hide_widget(window.app_handle());
                }
            }
            // The window gone, and its Meeting tab with it: nobody watches
            // the levels any more. A recording in progress goes on, the
            // small window and the tray icon say so.
            if window.label() == tray::SETTINGS && matches!(event, WindowEvent::Destroyed) {
                meeting::watch(window.app_handle(), false);
            }
        })
        .build(tauri::generate_context!())
        .expect("could not start OpenHiNotes Dictation");

    app.run(|app, event| match event {
        // Closing the window with the tabs must not quit a tray app. Only an
        // explicit exit (the Quit menu) carries a code.
        RunEvent::ExitRequested {
            api, code: None, ..
        } => api.prevent_exit(),
        // Quitting in the middle of a meeting keeps what was recorded
        RunEvent::Exit => meeting::shutdown(app),
        _ => {}
    });
}
