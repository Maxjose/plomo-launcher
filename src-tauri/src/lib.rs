//! PLOMO Launcher backend (Tauri v2).
//!
//! Module map (see PLOMO_LAUNCHER_V2_PLAN.md):
//! - `paths`     data folders per OS (Windows / macOS) and portable mode
//! - `config`    persistent settings (language, memory, release/alpha channel)
//! - `commands`  IPC commands exposed to the web interface
//! - `accounts`  Microsoft and offline accounts            (phase 3)
//! - `updater`   modpack manifest, downloads and verify     (phase 1)
//! - `minecraft` metadata, Java runtime and game launch     (phase 2)

mod accounts;
mod commands;
mod config;
mod error;
mod migration;
mod minecraft;
mod paths;
mod state;
mod updater;

use tauri::Manager;

pub fn run() {
    tauri::Builder::default()
        .plugin(
            tauri_plugin_log::Builder::new()
                .targets([
                    tauri_plugin_log::Target::new(tauri_plugin_log::TargetKind::Stdout),
                    tauri_plugin_log::Target::new(tauri_plugin_log::TargetKind::LogDir {
                        file_name: Some("launcher".into()),
                    }),
                ])
                .level(log::LevelFilter::Info)
                .max_file_size(2_000_000)
                .rotation_strategy(tauri_plugin_log::RotationStrategy::KeepOne)
                .build(),
        )
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_process::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .setup(|app| {
            let paths = paths::DataPaths::resolve(app.handle())?;
            paths.ensure()?;
            let settings = config::Settings::load(&paths.settings_file());
            log::info!(
                "PLOMO Launcher {} ({}/{}) data={} portable={}",
                app.package_info().version,
                std::env::consts::OS,
                std::env::consts::ARCH,
                paths.root.display(),
                paths.portable
            );
            app.manage(state::AppState::new(paths, settings));
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::app_info,
            commands::get_settings,
            commands::save_settings,
            commands::open_game_dir,
            commands::open_logs_dir,
            commands::read_latest_log,
            commands::detect_v1_migration,
            commands::import_v1_data,
            commands::pack_status,
            commands::pack_check,
            commands::pack_install,
            commands::pack_verify,
            commands::pack_cancel,
            commands::accounts_list,
            commands::account_add_offline,
            commands::account_login_microsoft,
            commands::account_cancel_login,
            commands::account_select,
            commands::account_remove,
            commands::launch_game,
        ])
        .run(tauri::generate_context!())
        .expect("error while running the PLOMO launcher");
}
