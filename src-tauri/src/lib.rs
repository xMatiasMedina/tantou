//! Tantou: application shell. Wires plugins, state and IPC commands.
//!
//! Layers: `commands` (IPC facade) → `session` / `recents` (state and
//! persistence) → `tantou_engine` (PDF writing) and `platform` (Windows shell).

mod agent;
mod ai;
mod commands;
mod error;
mod fonts;
mod glass;
mod icon_tint;
mod launch;
mod platform;
mod recents;
mod session;
mod web;
mod window_manager;

use commands::Recents;
use recents::RecentStore;
use session::Sessions;
use tauri::Manager;
use tauri_plugin_window_state::StateFlags;
use window_manager::{LastRoute, PendingOpens};

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        // Must be first: a second launch (double-clicked PDF) is forwarded here and exits.
        .plugin(tauri_plugin_single_instance::init(|app, argv, cwd| {
            let files = launch::document_args(argv, std::path::Path::new(&cwd));
            // This callback runs on the event loop; building a webview window there
            // deadlocks on Windows, so the routing runs on its own thread.
            let app = app.clone();
            let ticket = window_manager::ticket();
            std::thread::spawn(move || window_manager::route(&app, files, ticket));
        }))
        .plugin(
            tauri_plugin_window_state::Builder::new()
                .with_state_flags(StateFlags::SIZE | StateFlags::POSITION | StateFlags::MAXIMIZED)
                .build(),
        )
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .manage(Sessions::default())
        .manage(PendingOpens::default())
        .manage(LastRoute::default())
        .setup(|app| {
            let data_dir = app.path().app_data_dir()?;
            app.manage(Recents::new(RecentStore::load(&data_dir)));
            app.manage(ai::AiState::new(&app.path().app_config_dir()?));
            app.manage(fonts::FontState::new(
                &app.path().app_config_dir()?,
                &app.path().app_local_data_dir()?,
            ));
            app.manage(agent::AgentState::new(
                &app.path().app_config_dir()?,
                &app.path().app_local_data_dir()?,
            ));
            let cwd = std::env::current_dir().unwrap_or_default();
            let files = launch::document_args(std::env::args(), &cwd);
            window_manager::open_initial(app.handle(), files)?;
            Ok(())
        })
        .on_window_event(|window, event| {
            if let tauri::WindowEvent::Destroyed = event {
                let app = window.app_handle();
                app.state::<Sessions>().close(window.label());
                app.state::<PendingOpens>().take(window.label());
            }
        })
        .invoke_handler(tauri::generate_handler![
            commands::take_launch_file,
            commands::open_document,
            commands::document_bytes,
            commands::replace_document_bytes,
            commands::set_document_password,
            commands::apply_edits,
            commands::append_files,
            commands::add_blank_page,
            commands::split_document,
            commands::save_document,
            commands::close_document,
            commands::list_recent,
            commands::update_recent,
            commands::remove_recent,
            commands::clear_recent,
            commands::reveal_in_folder,
            commands::read_pdf_file,
            commands::system_info,
            commands::open_default_apps_settings,
            ai::ai_get_settings,
            ai::ai_save_settings,
            ai::ai_list_models,
            ai::ai_chat,
            ai::ai_cancel,
            agent::agent_get_status,
            agent::agent_save_settings,
            agent::agent_sign_in,
            agent::agent_cancel_sign_in,
            agent::agent_sign_out,
            agent::agent_prompt,
            agent::agent_cancel,
            agent::agent_tool_result,
            agent::agent_end_conversation,
            fonts::fonts_list,
            fonts::fonts_download,
            fonts::fonts_pick,
            fonts::fonts_bytes,
            commands::document_inventory,
            commands::image_fetch,
            web::web_fetch,
        ])
        .run(tauri::generate_context!())
        .unwrap_or_else(|err| {
            eprintln!("tantou: failed to start: {err}");
            std::process::exit(1);
        });
}
