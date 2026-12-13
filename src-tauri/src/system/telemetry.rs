use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::OnceLock;
use std::time::Duration;
use parking_lot::{Condvar, Mutex};
use tauri::{AppHandle, Emitter};

use crate::driver::ec_bridge::SharedEcBridge;
use crate::driver::gpu_bridge::SharedGpuBridge;
use crate::commands::system_cmd::collect_hardware_state;

static ACTIVE_SUBSCRIBERS: AtomicU32 = AtomicU32::new(0);
static MAIN_WINDOW_VISIBLE: AtomicBool = AtomicBool::new(true);
static SCREEN_SUSPENDED: AtomicBool = AtomicBool::new(false);
static TELEMETRY_WAKE_LOCK: Mutex<u64> = Mutex::new(0);
static TELEMETRY_WAKE_CV: Condvar = Condvar::new();

/// 立即唤醒处于休眠中的遥测心跳线程，避免打开主界面时干等 20s 待机倒计时
pub fn wake_telemetry_loop() {
    let mut seq = TELEMETRY_WAKE_LOCK.lock();
    *seq = seq.wrapping_add(1);
    TELEMETRY_WAKE_CV.notify_all();
}

/// 可被 `wake_telemetry_loop()` 提前打断的休眠，通过版本号避免丢失唤醒信号
fn sleep_interruptible(last_seq: u64, duration: Duration) {
    let mut seq = TELEMETRY_WAKE_LOCK.lock();
    if *seq != last_seq {
        return;
    }
    let _ = TELEMETRY_WAKE_CV.wait_for(&mut seq, duration);
}

fn get_subscribed_sensors() -> &'static Mutex<HashMap<String, HashSet<String>>> {
    static SENSORS: OnceLock<Mutex<HashMap<String, HashSet<String>>>> = OnceLock::new();
    SENSORS.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Register a widget or external consumer with specific sensor needs
pub fn register_consumer(consumer_id: &str, sensors: &[String]) {
    let mut map = get_subscribed_sensors().lock();
    let set: HashSet<String> = sensors.iter().cloned().collect();
    map.insert(consumer_id.to_string(), set);
    let count = map.len() as u32;
    ACTIVE_SUBSCRIBERS.store(count, Ordering::SeqCst);
    crate::log_info!(
        "TELEMETRY",
        "Registered consumer '{}' with {} sensors. Total active consumers: {}",
        consumer_id,
        sensors.len(),
        count
    );
    wake_telemetry_loop();
}

/// Unregister a widget or external consumer when closed
pub fn unregister_consumer(consumer_id: &str) {
    let mut map = get_subscribed_sensors().lock();
    if map.remove(consumer_id).is_some() {
        let count = map.len() as u32;
        ACTIVE_SUBSCRIBERS.store(count, Ordering::SeqCst);
        crate::log_info!(
            "TELEMETRY",
            "Unregistered consumer '{}'. Remaining active consumers: {}",
            consumer_id,
            count
        );
    }
}

/// Report main console window visibility (foreground vs tray)
pub fn set_main_window_visible(visible: bool) {
    let old = MAIN_WINDOW_VISIBLE.swap(visible, Ordering::SeqCst);
    if old != visible {
        crate::log_info!(
            "TELEMETRY",
            "Main window visibility changed to: {}. (Heartbeat policy updated)",
            visible
        );
    }
    if visible {
        wake_telemetry_loop();
    }
}

static REBOOT_FREEZE: AtomicBool = AtomicBool::new(false);

/// Report system reboot in progress to completely freeze telemetry polling and GPU hardware access
pub fn set_reboot_freeze(freeze: bool) {
    REBOOT_FREEZE.store(freeze, Ordering::SeqCst);
    if freeze {
        crate::log_info!("TELEMETRY", "System reboot initiated: telemetry heartbeat completely frozen.");
    } else {
        wake_telemetry_loop();
    }
}

/// Report screen lock / display sleep event from power listener
pub fn set_screen_suspended(suspended: bool) {
    let old = SCREEN_SUSPENDED.swap(suspended, Ordering::SeqCst);
    if old != suspended {
        crate::log_info!(
            "TELEMETRY",
            "Screen suspended changed to: {}. (Telemetry loop parked/resumed)",
            suspended
        );
    }
    if !suspended {
        wake_telemetry_loop();
    }
}

/// Check if telemetry heartbeat should be actively pulsing (Level 1)
pub fn is_telemetry_active() -> bool {
    if REBOOT_FREEZE.load(Ordering::Relaxed) || SCREEN_SUSPENDED.load(Ordering::Relaxed) {
        return false;
    }
    MAIN_WINDOW_VISIBLE.load(Ordering::Relaxed)
        || ACTIVE_SUBSCRIBERS.load(Ordering::Relaxed) > 0
        || crate::system::watcher_hub::has_active_telemetry_watchers()
}

/// Determine whether NVIDIA dGPU queries (NVAPI) should be executed
/// CRITICAL DEFENSE: If no GPU metrics are requested and main console is closed,
/// NEVER query GPU to prevent waking up NVIDIA dGPU from D3Cold ultra-low power state.
pub fn should_query_gpu() -> bool {
    if MAIN_WINDOW_VISIBLE.load(Ordering::Relaxed) {
        return true;
    }
    if crate::system::watcher_hub::should_query_gpu_for_watchers() {
        return true;
    }
    let map = get_subscribed_sensors().lock();
    for (_id, sensors) in map.iter() {
        if sensors.is_empty() {
            // Empty sensors list in declaration means "all metrics required"
            return true;
        }
        for s in sensors {
            if s.starts_with("gpu") {
                return true;
            }
        }
    }
    false
}

/// Start the background dynamic telemetry heartbeat loop
pub fn start_telemetry_loop(
    app: Option<AppHandle>,
    ec_bridge: SharedEcBridge,
    gpu_bridge: SharedGpuBridge,
) {
    std::thread::Builder::new()
        .name("openrevo-telemetry-heartbeat".to_string())
        .spawn(move || {
            crate::log_info!("TELEMETRY", "Adaptive dynamic telemetry heartbeat loop initialized.");
            let mut was_active = false;
            loop {
                let wake_seq = *TELEMETRY_WAKE_LOCK.lock();

                // State 0: System reboot in progress -> Complete freeze to release bus
                if REBOOT_FREEZE.load(Ordering::Relaxed) {
                    sleep_interruptible(wake_seq, Duration::from_millis(2000));
                    continue;
                }

                // State 3: Screen suspended / Lock screen -> Deep Freeze
                if SCREEN_SUSPENDED.load(Ordering::Relaxed) {
                    sleep_interruptible(wake_seq, Duration::from_millis(2000));
                    continue;
                }

                if is_telemetry_active() {
                    was_active = true;
                    // State 1: Active Pulse (1.5s interval)
                    let query_gpu = should_query_gpu();
                    let state = collect_hardware_state(&ec_bridge, &gpu_bridge, query_gpu);
                    if !SCREEN_SUSPENDED.load(Ordering::SeqCst) && !REBOOT_FREEZE.load(Ordering::SeqCst) {
                        if let Some(ref a) = app {
                            let _ = a.emit("hardware-state-updated", &state);
                        }
                        if let Ok(v) = serde_json::to_value(&state) {
                            crate::system::native_wry::broadcast_event("hardware-state-updated", &v);
                        }
                        crate::system::watcher_hub::evaluate_telemetry_watchers(&state);
                        if crate::system::slint_window::is_slint_running() {
                            crate::system::slint_window::sync_slint_telemetry(&state);
                        }
                        crate::system::slint_window::actions::plugins::broadcast_telemetry_to_slint_widgets(&state);
                    }
                    sleep_interruptible(wake_seq, Duration::from_millis(1500));
                } else {
                    if was_active {
                        was_active = false;
                        crate::system::process::trim_process_working_set();
                    }
                    // State 2: Standby Low Power (20s slow heartbeat, zero events emitted)
                    sleep_interruptible(wake_seq, Duration::from_secs(20));
                }
            }
        })
        .expect("Failed to spawn openrevo telemetry heartbeat thread");
}

#[tauri::command]
pub fn report_window_visibility(visible: bool) -> Result<(), String> {
    set_main_window_visible(visible);
    Ok(())
}

#[tauri::command]
pub fn get_telemetry_heartbeat_status() -> Result<serde_json::Value, String> {
    let consumers = ACTIVE_SUBSCRIBERS.load(Ordering::Relaxed);
    let main_visible = MAIN_WINDOW_VISIBLE.load(Ordering::Relaxed);
    let screen_suspended = SCREEN_SUSPENDED.load(Ordering::Relaxed);
    let active = is_telemetry_active();
    let query_gpu = should_query_gpu();

    Ok(serde_json::json!({
        "active": active,
        "consumers": consumers,
        "main_visible": main_visible,
        "screen_suspended": screen_suspended,
        "query_gpu": query_gpu,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn regression_consumer_registration_is_idempotent() {
        let id = "telemetry-regression";
        let initial = ACTIVE_SUBSCRIBERS.load(Ordering::SeqCst);
        register_consumer(id, &["cpu_temp".into()]);
        register_consumer(id, &["gpu_temp".into()]);
        assert_eq!(ACTIVE_SUBSCRIBERS.load(Ordering::SeqCst), initial + 1);
        assert!(get_subscribed_sensors().lock()[id].contains("gpu_temp"));
        unregister_consumer(id);
        unregister_consumer(id);
        assert_eq!(ACTIVE_SUBSCRIBERS.load(Ordering::SeqCst), initial);
    }
}
