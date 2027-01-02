use parking_lot::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::OnceLock;
use std::thread;
use std::time::Instant;
use tauri::{AppHandle, Emitter};
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    keybd_event, GetAsyncKeyState, GetKeyState, KEYBD_EVENT_FLAGS, KEYEVENTF_KEYUP, VK_CAPITAL,
    VK_CONTROL, VK_LCONTROL, VK_LMENU, VK_LSHIFT, VK_LWIN, VK_MENU, VK_NUMLOCK, VK_RCONTROL,
    VK_RMENU, VK_RSHIFT, VK_RWIN, VK_SCROLL, VK_SHIFT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, DispatchMessageW, GetMessageW, SetWindowsHookExW, TranslateMessage,
    UnhookWindowsHookEx, KBDLLHOOKSTRUCT, MSG, WH_KEYBOARD_LL, WM_KEYDOWN, WM_KEYUP, WM_QUIT,
    WM_SYSKEYDOWN, WM_SYSKEYUP,
};

extern "system" {
    fn GetCurrentThreadId() -> u32;
}

static WIN_KEY_LOCKED: AtomicBool = AtomicBool::new(false);
static WIN_PHYSICALLY_DOWN: AtomicBool = AtomicBool::new(false);
static CTRL_PHYSICALLY_DOWN: AtomicBool = AtomicBool::new(false);
static HOOK_THREAD_ID: AtomicU32 = AtomicU32::new(0);
static HOOK_STATE_LOCK: Mutex<()> = Mutex::new(());
static APP_HANDLE: OnceLock<AppHandle> = OnceLock::new();

// Tracked toggle states (Caps Lock, Num Lock, Scroll Lock)
static CAPS_STATE: AtomicBool = AtomicBool::new(false);
static NUM_STATE: AtomicBool = AtomicBool::new(false);
static SCROLL_STATE: AtomicBool = AtomicBool::new(false);

static LAST_CAPS_PRESS: Mutex<Option<Instant>> = Mutex::new(None);
static LAST_NUM_PRESS: Mutex<Option<Instant>> = Mutex::new(None);
static LAST_SCROLL_PRESS: Mutex<Option<Instant>> = Mutex::new(None);

type LockNotification = (&'static str, bool);
static LOCK_NOTIFICATIONS: OnceLock<std::sync::mpsc::SyncSender<LockNotification>> =
    OnceLock::new();

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn regression_lock_notifications_keep_order_without_blocking_the_keyboard_hook() {
        let (entered_tx, entered_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let (seen_tx, seen_rx) = std::sync::mpsc::channel();
        let mut first = true;
        let (sender, worker) = spawn_lock_notifier(move |event| {
            if first {
                first = false;
                entered_tx.send(()).unwrap();
                release_rx.recv().unwrap();
            }
            seen_tx.send(event).unwrap();
        })
        .unwrap();
        sender.try_send(("caps", true)).unwrap();
        entered_rx
            .recv_timeout(std::time::Duration::from_secs(2))
            .unwrap();
        for index in 0..64 {
            sender.try_send(("num", index % 2 == 0)).unwrap();
        }
        assert!(matches!(
            sender.try_send(("scroll", true)),
            Err(std::sync::mpsc::TrySendError::Full(_))
        ));
        release_tx.send(()).unwrap();
        drop(sender);
        worker.join().unwrap();
        assert_eq!(
            seen_rx.try_iter().collect::<Vec<_>>(),
            std::iter::once(("caps", true))
                .chain((0..64).map(|index| ("num", index % 2 == 0)))
                .collect::<Vec<_>>()
        );
    }
}

fn spawn_lock_notifier(
    mut notify: impl FnMut(LockNotification) + Send + 'static,
) -> std::io::Result<(
    std::sync::mpsc::SyncSender<LockNotification>,
    std::thread::JoinHandle<()>,
)> {
    // shortcut: Drop notifications when 64 are queued; coalesce states if slow OSD writes make this frequent.
    let (sender, receiver) = std::sync::mpsc::sync_channel(64);
    let worker = thread::Builder::new()
        .name("lock-key-notifications".into())
        .spawn(move || {
            for notification in receiver {
                notify(notification);
            }
        })?;
    Ok((sender, worker))
}

fn init_lock_notifications(app: Option<AppHandle>) {
    if LOCK_NOTIFICATIONS.get().is_some() {
        return;
    }
    match spawn_lock_notifier(move |(name, locked)| {
        crate::log_info!("HOOKS", "{} Lock toggled to {}", name, locked);
        crate::system::osd_window::show_key_lock_toast(name, locked);
        if let Some(ref a) = app {
            crate::system::osd_window::wake_osd_if_enabled(a);
            let event = format!("{}-lock-changed", name);
            let _ = a.emit(&event, locked);
            let _ = a.emit_to("main", &event, locked);
            let _ = a.emit_to("osd", &event, locked);
        }
    }) {
        Ok((sender, _worker)) => {
            let _ = LOCK_NOTIFICATIONS.set(sender);
        }
        Err(error) => crate::log_error!(
            "HOOKS",
            "Failed to start lock notification worker: {}",
            error
        ),
    }
}

/// Query true live lock key toggle state safely
unsafe fn query_hardware_lock_state(vk: u16) -> bool {
    (GetKeyState(vk as i32) & 1) != 0
}

unsafe extern "system" fn low_level_keyboard_proc(
    n_code: i32,
    w_param: WPARAM,
    l_param: LPARAM,
) -> LRESULT {
    if n_code >= 0 {
        let msg = w_param.0 as u32;
        let kbd_struct = *(l_param.0 as *const KBDLLHOOKSTRUCT);

        // 自己注入的触摸板热键（Win+Ctrl+F24）直接放行，避免合成的 VK_LWIN / 热键事件
        // 命中下面的 WIN_KEY_LOCKED 拦截、交互灯效采集或快捷键分发。
        if kbd_struct.dwExtraInfo == crate::system::switches::touchpad::SYNTHETIC_KEY_TAG {
            return CallNextHookEx(None, n_code, w_param, l_param);
        }
        let vk = kbd_struct.vkCode as u16;

        // Bypass dummy mask key (0xE8) from interfering with interactive lighting or lock logic
        if vk == 0xE8 {
            return CallNextHookEx(None, n_code, w_param, l_param);
        }

        // Global Ctrl modifier key monitor for desktop widgets temporary drag/unlock preview
        if vk == VK_CONTROL.0 || vk == VK_LCONTROL.0 || vk == VK_RCONTROL.0 {
            if msg == WM_KEYDOWN || msg == WM_SYSKEYDOWN {
                if !CTRL_PHYSICALLY_DOWN.swap(true, Ordering::SeqCst) {
                    notify_ctrl_modifier_state(true);
                }
            } else if msg == WM_KEYUP || msg == WM_SYSKEYUP {
                if CTRL_PHYSICALLY_DOWN.swap(false, Ordering::SeqCst) {
                    notify_ctrl_modifier_state(false);
                }
            }
        }

        // 1. Win Key Lock Software Interception
        if WIN_KEY_LOCKED.load(Ordering::SeqCst) {
            if vk == VK_LWIN.0 || vk == VK_RWIN.0 {
                let is_injected = (kbd_struct.flags.0 & 0x10) != 0;
                if !is_injected {
                    // Industry-standard MenuMaskKey technique (AutoHotkey / PowerToys):
                    // When Windows detects a standalone Win key release without any intervening keys,
                    // the Windows Shell (explorer.exe) triggers the Start Menu from the kernel input path,
                    // completely bypassing normal window message queues even if WH_KEYBOARD_LL returns 1!
                    // Furthermore, once popped up, subsequent Win presses cannot dismiss it because the hook eats them.
                    // Emitting unassigned dummy virtual-key 0xE8 down+up breaks the standalone modifier sequence,
                    // guaranteeing 100% that the Start Menu will NEVER be invoked, while swallowing Win key completely.
                    if msg == WM_KEYDOWN || msg == WM_SYSKEYDOWN {
                        if !WIN_PHYSICALLY_DOWN.swap(true, Ordering::SeqCst) {
                            keybd_event(0xE8, 0, KEYBD_EVENT_FLAGS(0), 0);
                            keybd_event(0xE8, 0, KEYEVENTF_KEYUP, 0);
                        }
                    } else if msg == WM_KEYUP || msg == WM_SYSKEYUP {
                        WIN_PHYSICALLY_DOWN.store(false, Ordering::SeqCst);
                        keybd_event(0xE8, 0, KEYBD_EVENT_FLAGS(0), 0);
                        keybd_event(0xE8, 0, KEYEVENTF_KEYUP, 0);
                    }
                }
                return LRESULT(1);
            }
        }

        // 0. Interactive lighting keystroke ingestion (0ms lock-free event push)
        if msg == WM_KEYDOWN || msg == WM_SYSKEYDOWN {
            crate::driver::streamer::tracker::push_interactive_key_event(vk as i32);

            // 0.05 Chassis Hardware Radio / Airplane Mode Hotkey (VK_F21 = 132)
            // NOTE: VK_F24 (135) with Ctrl+Win is the official Microsoft Windows Precision Touchpad (PTP)
            // toggle shortcut sent by laptop keyboard firmware on Fn+F5.
            // It MUST NEVER be treated as a radio/Wi-Fi hotkey, otherwise Fn+F5 toggles Wi-Fi unexpectedly!
            if vk == 132 {
                static LAST_RADIO_VK: std::sync::Mutex<Option<Instant>> = std::sync::Mutex::new(None);
                let should_fire = {
                    let mut last = LAST_RADIO_VK.lock().unwrap();
                    let ok = match *last {
                        Some(t) => t.elapsed() >= std::time::Duration::from_millis(400),
                        None => true,
                    };
                    if ok { *last = Some(Instant::now()); }
                    ok
                };
                if should_fire {
                    let current_wifi = crate::system::switches::radio::get_realtime_wifi_state()
                        .unwrap_or_else(|| crate::system::config::load_config().wifi_enabled);
                    let next_wifi = !current_wifi;
                    crate::log_info!("HOOKS", "Hardware Radio key (VK={}) detected! Toggling Wi-Fi: {} -> {}", vk, current_wifi, next_wifi);
                    let _ = crate::system::device_switches::set_switch("wifi", next_wifi);
                    crate::system::osd_window::show_device_switch("wifi", next_wifi);
                    crate::system::slint_window::send_slint_ipc_message(serde_json::json!({
                        "action": "sync_state",
                        "wifi_enabled": next_wifi
                    }));
                    if let Some(app) = APP_HANDLE.get() {
                        crate::system::osd_window::wake_osd_if_enabled(app);
                        let _ = app.emit("wifi-state-changed", next_wifi);
                        let _ = app.emit_to("main", "wifi-state-changed", next_wifi);
                        let _ = app.emit_to("osd", "wifi-state-changed", next_wifi);
                        crate::system::native_wry::broadcast_event("wifi-state-changed", &serde_json::json!(next_wifi));
                    }
                    return LRESULT(1);
                }
            }

            // 0.1 Universal Shortcut Bus (Route 2: Hardware & System Shortcut Dispatch)
            if let Some(app) = APP_HANDLE.get() {
                let is_alt = (kbd_struct.flags.0 & 0x20) != 0
                    || (GetAsyncKeyState(VK_MENU.0 as i32) as u16 & 0x8000) != 0
                    || (GetAsyncKeyState(VK_LMENU.0 as i32) as u16 & 0x8000) != 0
                    || (GetAsyncKeyState(VK_RMENU.0 as i32) as u16 & 0x8000) != 0;
                let is_ctrl = (GetAsyncKeyState(VK_CONTROL.0 as i32) as u16 & 0x8000) != 0
                    || (GetAsyncKeyState(VK_LCONTROL.0 as i32) as u16 & 0x8000) != 0
                    || (GetAsyncKeyState(VK_RCONTROL.0 as i32) as u16 & 0x8000) != 0;
                let is_shift = (GetAsyncKeyState(VK_SHIFT.0 as i32) as u16 & 0x8000) != 0
                    || (GetAsyncKeyState(VK_LSHIFT.0 as i32) as u16 & 0x8000) != 0
                    || (GetAsyncKeyState(VK_RSHIFT.0 as i32) as u16 & 0x8000) != 0;
                let is_win = (GetAsyncKeyState(VK_LWIN.0 as i32) as u16 & 0x8000) != 0
                    || (GetAsyncKeyState(VK_RWIN.0 as i32) as u16 & 0x8000) != 0;

                if crate::system::shortcuts::check_match_and_trigger(
                    app, vk, is_ctrl, is_alt, is_shift, is_win,
                ) {
                    return LRESULT(1);
                }
            }
        }

        // 2. Lock Keys Notification (Caps Lock, Num Lock, Scroll Lock)
        // Trigger on WM_KEYDOWN/WM_SYSKEYDOWN with 180ms debounce to filter typematic auto-repeats.
        // At this hook callback point, GetKeyState returns the state BEFORE the key toggle takes effect;
        // checking `(GetKeyState(vk) & 1) == 0` guarantees the exact new state after this toggle.
        if msg == WM_KEYDOWN || msg == WM_SYSKEYDOWN {
            if LOCK_NOTIFICATIONS.get().is_some() {
                if vk == VK_CAPITAL.0 {
                    let mut last = LAST_CAPS_PRESS.lock();
                    let should_fire = match *last {
                        Some(t) => t.elapsed() >= std::time::Duration::from_millis(180),
                        None => true,
                    };
                    if should_fire {
                        *last = Some(Instant::now());
                        drop(last);

                        let new_val = (GetKeyState(VK_CAPITAL.0 as i32) & 1) == 0;
                        CAPS_STATE.store(new_val, Ordering::SeqCst);
                        if let Some(sender) = LOCK_NOTIFICATIONS.get() {
                            let _ = sender.try_send(("caps", new_val));
                        }
                    }
                } else if vk == VK_NUMLOCK.0 {
                    let mut last = LAST_NUM_PRESS.lock();
                    let should_fire = match *last {
                        Some(t) => t.elapsed() >= std::time::Duration::from_millis(180),
                        None => true,
                    };
                    if should_fire {
                        *last = Some(Instant::now());
                        drop(last);

                        let new_val = (GetKeyState(VK_NUMLOCK.0 as i32) & 1) == 0;
                        NUM_STATE.store(new_val, Ordering::SeqCst);
                        if let Some(sender) = LOCK_NOTIFICATIONS.get() {
                            let _ = sender.try_send(("num", new_val));
                        }
                    }
                } else if vk == VK_SCROLL.0 {
                    let mut last = LAST_SCROLL_PRESS.lock();
                    let should_fire = match *last {
                        Some(t) => t.elapsed() >= std::time::Duration::from_millis(180),
                        None => true,
                    };
                    if should_fire {
                        *last = Some(Instant::now());
                        drop(last);

                        let new_val = (GetKeyState(VK_SCROLL.0 as i32) & 1) == 0;
                        SCROLL_STATE.store(new_val, Ordering::SeqCst);
                        if let Some(sender) = LOCK_NOTIFICATIONS.get() {
                            let _ = sender.try_send(("scroll", new_val));
                        }
                    }
                }
            }
        }
    }
    CallNextHookEx(None, n_code, w_param, l_param)
}

pub fn is_win_key_locked() -> bool {
    WIN_KEY_LOCKED.load(Ordering::SeqCst)
}

/// Initialize the permanent low-level keyboard hook with its dedicated message pump
pub fn init_hooks(app: Option<&AppHandle>) {
    if let Some(a) = app {
        let _ = APP_HANDLE.set(a.clone());
    }
    init_lock_notifications(app.cloned());

    // Query initial hardware toggle states
    unsafe {
        let init_caps = query_hardware_lock_state(VK_CAPITAL.0);
        let init_num = query_hardware_lock_state(VK_NUMLOCK.0);
        let init_scroll = query_hardware_lock_state(VK_SCROLL.0);

        CAPS_STATE.store(init_caps, Ordering::SeqCst);
        NUM_STATE.store(init_num, Ordering::SeqCst);
        SCROLL_STATE.store(init_scroll, Ordering::SeqCst);

        crate::log_info!(
            "HOOKS",
            "Keyboard lock states initialized: Caps={}, Num={}, Scroll={}",
            init_caps,
            init_num,
            init_scroll
        );
    }

    crate::system::shortcuts::init_shortcuts();

    ensure_hook_running();
}

fn ensure_hook_running() {
    let _guard = HOOK_STATE_LOCK.lock();
    let current_tid = HOOK_THREAD_ID.load(Ordering::SeqCst);
    if current_tid != 0 {
        return;
    }

    thread::spawn(|| {
        unsafe {
            let tid = GetCurrentThreadId();
            HOOK_THREAD_ID.store(tid, Ordering::SeqCst);

            let hook = match SetWindowsHookExW(
                WH_KEYBOARD_LL,
                Some(low_level_keyboard_proc),
                HINSTANCE(std::ptr::null_mut()),
                0,
            ) {
                Ok(h) => h,
                Err(e) => {
                    crate::log_error!(
                        "HOOKS",
                        "Failed to install low-level keyboard hook: {:?}",
                        e
                    );
                    HOOK_THREAD_ID.store(0, Ordering::SeqCst);
                    return;
                }
            };

            crate::log_info!(
                "HOOKS",
                "Low-level keyboard hook installed successfully (TID: {})",
                tid
            );

            // Win32 Message Pump for WH_KEYBOARD_LL
            let mut msg = MSG::default();
            while GetMessageW(&mut msg, HWND(std::ptr::null_mut()), 0, 0).as_bool() {
                if msg.message == WM_QUIT {
                    break;
                }
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }

            let _ = UnhookWindowsHookEx(hook);
            HOOK_THREAD_ID.store(0, Ordering::SeqCst);
            crate::log_info!("HOOKS", "Low-level keyboard hook unhooked");
        }
    });
}

pub fn set_win_key_locked(locked: bool) {
    WIN_KEY_LOCKED.store(locked, Ordering::SeqCst);
    if !locked {
        WIN_PHYSICALLY_DOWN.store(false, Ordering::SeqCst);
    }
    ensure_hook_running();
}

fn notify_ctrl_modifier_state(down: bool) {
    crate::system::native_wry::notify_ctrl_modifier(down);
    crate::system::slint_window::actions::plugins::broadcast_ctrl_modifier_to_slint_widgets(down);
}
