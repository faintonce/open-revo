use tauri::AppHandle;
use tauri::Manager;
use super::super::dialog::open_file_dialog;
use super::super::sync::sync_slint_display_state;
use super::super::{
    connected_monitor, same_monitor, select_monitor, selected_monitor, send_slint_ipc_message,
    LAST_CLOUD_ICC_HIT,
};
use crate::system::cloud_icc::{get_cloud_icc_identity_for_monitor, ExtractedIccItem};
use crate::system::display::{get_all_monitors, DisplayMonitor};

const MONITOR_UNAVAILABLE: &str = "所选显示器已断开，请重新选择显示器";

fn color_device() -> Option<DisplayMonitor> {
    selected_monitor(&get_all_monitors()).cloned()
}

fn ensure_connected(target: &DisplayMonitor) -> Result<(), String> {
    connected_monitor(&get_all_monitors(), target)
        .map(|_| ())
        .ok_or_else(|| MONITOR_UNAVAILABLE.into())
}

fn send_cloud_toast(toast: &str) {
    send_slint_ipc_message(serde_json::json!({ "action": "cloud_icc_toast", "toast": toast }));
}

fn send_cloud_search_failure(toast: &str) {
    send_slint_ipc_message(serde_json::json!({
        "action": "sync_cloud_icc_hit",
        "hit_found": false,
        "toast": toast
    }));
}

async fn import_profile(target: &DisplayMonitor, file_name: String, bytes: Vec<u8>) -> Result<(), String> {
    ensure_connected(target)?;
    crate::commands::display_cmd::import_custom_color_profile(file_name, bytes, Some(target.device_name.clone())).await?;
    Ok(())
}

pub fn handle(action: &str, val: &serde_json::Value, app: Option<&AppHandle>) -> bool {
    match action {
        "set_gpu_mode" => {
            if let Some(gm) = val.get("gpu_mode").and_then(|m| m.as_str()) {
                let mode = gm.to_string();
                if mode.eq_ignore_ascii_case("igpu") {
                    let caps = crate::driver::uefi_nvram::probe_gpu_capabilities();
                    let is_tri_mode = if caps.is_safety_locked {
                        caps.user_unlocked
                    } else {
                        caps.supports_igpu_only
                    };
                    if !is_tri_mode {
                        crate::log_error!(
                            "GPU_SECURITY",
                            "Blocked attempt to switch to iGPU mode on Dual-Mode hardware to prevent bricking: {:?}",
                            caps.reason_igpu_unsupported
                        );
                        sync_slint_display_state();
                        return true;
                    }
                }
                let restart = val.get("restart").and_then(|r| r.as_bool());
                let res = if let Some(app) = app {
                    let gpu_state: tauri::State<crate::driver::gpu_bridge::SharedGpuBridge> = app.state();
                    crate::commands::hardware_cmd::set_gpu_mode(app.clone(), mode, restart, gpu_state)
                } else {
                    let gpu_state = crate::driver::gpu_bridge::get_global_gpu();
                    crate::commands::tuning_cmd::set_gpu_mode_internal(mode, restart, &gpu_state)
                };
                if let Err(err) = res {
                    crate::log_error!("GPU_MODE", "Slint set_gpu_mode failed: {}", err);
                }
                sync_slint_display_state();
            }
            true
        }
        "switch_refresh_rate" => {
            if let Some(hz) = val.get("hz").and_then(|h| h.as_i64()) {
                if let Some(monitor) = color_device() {
                    if !monitor.is_primary && !monitor.is_internal {
                        let _ = crate::commands::display_cmd::set_display_monitor_refresh_rate(
                            monitor.device_name, hz as u32,
                        );
                    } else {
                        let _ = crate::commands::hardware_cmd::switch_refresh_rate(hz as u32);
                    }
                }
            }
            true
        }
        "select_monitor_index" => {
            if let Some(idx) = val.get("index").and_then(|i| i.as_u64()) {
                select_monitor(idx as usize);
                sync_slint_display_state();
            }
            true
        }
        "toggle_auto_min_hz" => {
            let cfg = crate::system::config::load_config();
            let next = !cfg.auto_min_refresh_on_battery;
            let _ = crate::commands::hardware_cmd::set_auto_min_refresh_on_battery(next);
            true
        }
        "set_brightness" => {
            if let Some(b) = val.get("brightness").and_then(|b| b.as_i64()) {
                let brightness = b as u8;
                if let Some(app) = app {
                    let app_clone = app.clone();
                    tauri::async_runtime::spawn(async move {
                        let _ = crate::commands::hardware_cmd::set_display_brightness(app_clone, brightness).await;
                    });
                } else {
                    std::thread::spawn(move || {
                        let _ = crate::system::display::set_brightness(brightness);
                    });
                }
            }
            true
        }
        "turn_off_screen" => {
            let _ = crate::commands::hardware_cmd::turn_off_screen();
            true
        }
        "set_display_tuning_enabled" => {
            let enabled = val.get("enabled").and_then(|e| e.as_bool()).unwrap_or(true);
            let _ = crate::commands::display_cmd::set_display_tuning_enabled(enabled);
            sync_slint_display_state();
            true
        }
        "toggle_display_tuning" => {
            let state = crate::commands::display_cmd::get_display_tuning_state();
            let _ = crate::commands::display_cmd::set_display_tuning_enabled(!state.enabled);
            sync_slint_display_state();
            true
        }
        "apply_display_tuning_preset" => {
            if let Some(preset_id) = val.get("preset_id").and_then(|p| p.as_str()) {
                let state = crate::commands::display_cmd::get_display_tuning_state();
                if let Some(target) = state.presets.into_iter().find(|p| p.id == preset_id) {
                    let _ = crate::commands::display_cmd::apply_display_color_preset(target);
                }
            }
            sync_slint_display_state();
            true
        }
        "update_display_tuning_slider" => {
            if let (Some(key), Some(raw_val)) = (val.get("key").and_then(|k| k.as_str()), val.get("value").and_then(|v| v.as_i64())) {
                let state = crate::commands::display_cmd::get_display_tuning_state();
                let mut active = state.active_preset.clone();
                match key {
                    "temp_k" => active.color_temp_k = raw_val as u32,
                    "saturation" => active.saturation = (raw_val as f32) / 100.0,
                    "contrast" => active.contrast = (raw_val as f32) / 100.0,
                    "gamma" => active.gamma = (raw_val as f32) / 100.0,
                    "gain_r" => active.gain_r = (raw_val as f32) / 100.0,
                    "gain_g" => active.gain_g = (raw_val as f32) / 100.0,
                    "gain_b" => active.gain_b = (raw_val as f32) / 100.0,
                    _ => {}
                }
                let _ = crate::system::display_tuning::apply_color_preset(&active);
                let _ = crate::commands::display_cmd::apply_display_color_preset(active);
            }
            true
        }
        "reset_display_tuning_preset" => {
            let state = crate::commands::display_cmd::get_display_tuning_state();
            let _ = crate::commands::display_cmd::reset_color_preset_to_default(state.active_preset.id);
            sync_slint_display_state();
            true
        }
        "import_display_tuning_file" => {
            tauri::async_runtime::spawn(async move {
                if let Some(file_path) = open_file_dialog("JSON 调色预设", "json") {
                    if let Ok(content) = std::fs::read_to_string(&file_path) {
                        let fname = file_path.file_name().and_then(|n| n.to_str()).map(|s| s.to_string());
                        let _ = crate::commands::display_cmd::import_color_preset_content(content, fname);
                        sync_slint_display_state();
                    }
                }
            });
            true
        }
        "export_display_tuning_file" => {
            tauri::async_runtime::spawn(async move {
                let state = crate::commands::display_cmd::get_display_tuning_state();
                let default_name = format!("{}.json", state.active_preset.id);
                if let Some(dest) = crate::commands::tuning_cmd::save_file_dialog(&default_name, "JSON 调色预设", "json") {
                    if let Ok(json) = serde_json::to_string_pretty(&state.active_preset) {
                        let _ = std::fs::write(&dest, json);
                    }
                }
            });
            true
        }
        "import_color_profile" => {
            if let Some(target) = color_device() {
                tauri::async_runtime::spawn(async move {
                    if let Some(path) = open_file_dialog("ICC/ICM 校色文件", "icc;*.icm") {
                        if let Ok(bytes) = std::fs::read(&path) {
                            let file_name = path.file_name().and_then(|n| n.to_str())
                                .unwrap_or("imported.icc").to_string();
                            let _ = import_profile(&target, file_name, bytes).await;
                            sync_slint_display_state();
                        }
                    }
                });
            }
            true
        }
        "open_cloud_icc" | "refresh_cloud_icc_identity" => {
            *LAST_CLOUD_ICC_HIT.lock() = None;
            let Some(target) = color_device() else {
                send_cloud_search_failure(MONITOR_UNAVAILABLE);
                return true;
            };
            tauri::async_runtime::spawn(async move {
                let result = tauri::async_runtime::spawn_blocking(move || get_cloud_icc_identity_for_monitor(&target)).await;
                if let Ok(Ok(id)) = result {
                    let panel = &id.monitors[0];
                    send_slint_ipc_message(serde_json::json!({
                        "action": "sync_cloud_icc_identity",
                        "panel_pnp": panel.pnp,
                        "panel_sn": if panel.panel_serial.is_empty() { "(无独立面板SN)" } else { &panel.panel_serial },
                        "bios_sn": id.bios_serial,
                        "mac_address": if id.mac_addresses.is_empty() { "未检出".into() } else { id.mac_addresses.join(" / ") },
                        "arch_name": id.arch_name,
                        "recommended_method": id.recommended_method
                    }));
                } else {
                    send_cloud_search_failure("未能识别所选显示器");
                }
            });
            true
        }
        "start_cloud_icc_search" => {
            *LAST_CLOUD_ICC_HIT.lock() = None;
            let Some(target) = color_device() else {
                send_cloud_search_failure(MONITOR_UNAVAILABLE);
                return true;
            };
            let mode = val.get("mode").and_then(|v| v.as_str()).unwrap_or("auto").to_string();
            tauri::async_runtime::spawn(async move {
                send_slint_ipc_message(serde_json::json!({
                    "action": "sync_cloud_icc_searching",
                    "is_searching": true,
                    "status": "正在连接云端校色数据库..."
                }));

                let search_target = target.clone();
                let result = tauri::async_runtime::spawn_blocking(move || get_cloud_icc_identity_for_monitor(&search_target)).await;
                let Ok(Ok(id)) = result else {
                    send_cloud_search_failure("未能识别所选显示器");
                    return;
                };
                let groups = [
                    ("50", id.candidates_method1),
                    ("40", id.candidates_method2),
                    ("auto", id.candidates_fallback),
                ];
                for (method, candidates) in groups {
                    if mode != "auto" && mode != method {
                        continue;
                    }
                    for candidate in candidates {
                        let result = crate::commands::display_cmd::fetch_cloud_icc_profile(candidate, Some(method.into()), None).await;
                        let Ok(hit) = result else { continue };
                        if hit.icc_profiles.is_empty() {
                            continue;
                        }
                        if !color_device().is_some_and(|current| same_monitor(&current, &target)) {
                            send_cloud_search_failure("所选显示器已更改，请重新搜索");
                            return;
                        }
                        let count = hit.icc_profiles.len();
                        let node = if hit.server_url.contains("uniwill") { "Uniwill (40系)" } else { "Aistone (50系)" };
                        let meta = format!("包大小: {:.1} KB · 节点: {} · 内含 {} 个有效色彩配置", hit.file_size as f64 / 1024.0, node, count);
                        let message = serde_json::json!({
                            "action": "sync_cloud_icc_hit",
                            "hit_found": true,
                            "file_name": hit.file_name,
                            "meta": meta,
                            "profiles": hit.icc_profiles.iter().map(|p| &p.file_name).collect::<Vec<_>>()
                        });
                        *LAST_CLOUD_ICC_HIT.lock() = Some((target, hit));
                        send_slint_ipc_message(message);
                        return;
                    }
                }
                send_cloud_search_failure("未找到所选显示器的出厂校色配置");
            });
            true
        }
        "apply_cloud_icc_profile" | "apply_all_cloud_icc_profiles" => {
            let Some(target) = color_device() else {
                send_cloud_toast(MONITOR_UNAVAILABLE);
                return true;
            };
            let profiles: Vec<ExtractedIccItem> = LAST_CLOUD_ICC_HIT.lock().as_ref()
                .filter(|(screen, _)| same_monitor(screen, &target))
                .map(|(_, hit)| {
                    if action == "apply_all_cloud_icc_profiles" {
                        hit.icc_profiles.clone()
                    } else {
                        let index = val.get("index").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
                        hit.icc_profiles.get(index).cloned().into_iter().collect()
                    }
                }).unwrap_or_default();
            if profiles.is_empty() {
                send_cloud_toast("请重新搜索所选显示器的出厂校色配置");
                return true;
            }
            tauri::async_runtime::spawn(async move {
                let count = profiles.len();
                for profile in profiles {
                    if let Err(err) = import_profile(&target, profile.file_name, profile.file_bytes).await {
                        sync_slint_display_state();
                        send_cloud_toast(&err);
                        return;
                    }
                }
                sync_slint_display_state();
                send_cloud_toast(&format!("已应用 {} 个出厂校色配置至 {}", count, target.friendly_name));
            });
            true
        }
        "apply_color_profile" => {
            if let Some(target) = color_device() {
                let prof_id = val.get("profile_id").or_else(|| val.get("profile_name"))
                    .and_then(|p| p.as_str()).unwrap_or("default_native").to_string();
                tauri::async_runtime::spawn(async move {
                    if ensure_connected(&target).is_ok() {
                        let _ = crate::commands::display_cmd::apply_color_profile(prof_id, Some(target.device_name)).await;
                    }
                    sync_slint_display_state();
                });
            }
            true
        }
        "set_miniled_status" | "toggle_miniled" => {
            let next_val = if let Some(en) = val.get("enabled").and_then(|v| v.as_bool()) {
                en
            } else {
                !crate::commands::display_cmd::get_miniled_status().unwrap_or(false)
            };
            tauri::async_runtime::spawn(async move {
                let _ = crate::commands::display_cmd::set_miniled_status(next_val).await;
                sync_slint_display_state();
            });
            true
        }
        _ => false,
    }
}
