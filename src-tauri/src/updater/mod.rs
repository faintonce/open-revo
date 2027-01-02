// OpenRevo - Auto Updater Module
// Pure ASCII compliant

pub mod types;
pub mod checker;
pub mod installer;

pub use types::*;
pub use checker::*;
pub use installer::*;

#[tauri::command]
pub async fn check_for_updates_cmd(
    channel: Option<String>,
    preferred_source: Option<String>,
) -> Result<UpdateCheckResult, String> {
    checker::check_for_updates(channel, preferred_source).await
}

pub async fn download_and_install_update(
    app: Option<tauri::AppHandle>,
    download_url: String,
    expected_sha256: String,
    filename: String,
    is_installer: bool,
) -> Result<(), String> {
    let downloaded_path = installer::download_update_asset(
        app.as_ref(),
        &download_url,
        &expected_sha256,
        &filename,
    )
    .await?;
    installer::apply_update(&downloaded_path, is_installer)?;
    crate::system::tray::IS_EXPLICIT_EXIT.store(true, std::sync::atomic::Ordering::SeqCst);
    if let Some(app) = app {
        app.exit(0);
    } else {
        crate::system::osd_window::shutdown_osd_process();
        crate::system::slint_window::shutdown_slint_process();
        crate::system::plugin_service::shutdown_all_plugin_services();
        crate::remove_core_pid_file();
        std::process::exit(0);
    }
    Ok(())
}

#[tauri::command]
pub async fn download_and_install_update_cmd(
    app: tauri::AppHandle,
    download_url: String,
    expected_sha256: String,
    filename: String,
    is_installer: bool,
) -> Result<(), String> {
    download_and_install_update(Some(app), download_url, expected_sha256, filename, is_installer).await
}
