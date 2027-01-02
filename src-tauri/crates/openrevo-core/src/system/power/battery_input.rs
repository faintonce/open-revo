// 供电输入信息：
//   - 适配器类型与额定功率：EC 供电类型字节 + 适配器额定功率编码
//   - 适配器实时瓦数：EC 适配器瓦数寄存器（ADDR_ADAPTER_WATTS 为主、ADDR_ADAPTER_WATTS_ALT 兜底）
//   - 电池充放功率：Windows 电池设备 IOCTL（BATTERY_QUERY_TAG / BATTERY_QUERY_STATUS），
//     拿不到速率时退回 NtPowerInformation SystemBatteryState
//   - 电池循环次数：EC 循环计数高低字节 → 电池信息 IOCTL → 电源报告兜底
//
// 只读实现，不写 EC / 不写 ACPI。
use crate::driver::wmi_ec;
use crate::hal::vault::battery::{
    IOCTL_BATTERY_QUERY_INFORMATION, IOCTL_BATTERY_QUERY_STATUS, IOCTL_BATTERY_QUERY_TAG,
};

#[cfg(target_os = "windows")]
const BATTERY_INFORMATION_LEVEL: u32 = 0;
#[cfg(target_os = "windows")]
const GENERIC_READ: u32 = 0x80000000;
#[cfg(target_os = "windows")]
const FILE_SHARE_READ_WRITE: u32 = 0x00000003;
#[cfg(target_os = "windows")]
const OPEN_EXISTING: u32 = 3;
#[cfg(target_os = "windows")]
const DIGCF_PRESENT: u32 = 0x00000002;
#[cfg(target_os = "windows")]
const DIGCF_DEVICEINTERFACE: u32 = 0x00000010;
#[cfg(target_os = "windows")]
const BATTERY_UNKNOWN_CAPACITY: u32 = 0xFFFFFFFF;
#[cfg(target_os = "windows")]
const BATTERY_UNKNOWN_RATE: i32 = i32::MIN;

#[repr(C)]
#[derive(Copy, Clone)]
struct Guid {
    data1: u32,
    data2: u16,
    data3: u16,
    data4: [u8; 8],
}

const GUID_DEVCLASS_BATTERY: Guid = Guid {
    data1: 0x72631E54,
    data2: 0x78A4,
    data3: 0x11D0,
    data4: [0xBC, 0xF7, 0x00, 0xAA, 0x00, 0xB7, 0xB3, 0x2A],
};

#[repr(C)]
struct SpDeviceInterfaceData {
    cb_size: u32,
    interface_class_guid: Guid,
    flags: u32,
    reserved: usize,
}

#[repr(C)]
struct SpDeviceInterfaceDetailData {
    cb_size: u32,
    device_path: [u16; 1],
}

#[repr(C)]
struct BatteryWaitStatus {
    tag: u32,
    timeout: u32,
    power_state: u32,
    low_capacity: u32,
    high_capacity: u32,
}

#[repr(C)]
#[derive(Default)]
struct BatteryStatus {
    power_state: u32,
    capacity: u32,
    voltage: u32,
    rate: i32,
}
#[repr(C)]
struct BatteryQueryInformation {
    tag: u32,
    information_level: u32,
    at_rate: i32,
}

// 只作为 IOCTL 输出缓冲区使用，字段按 ABI 排布，不需要逐个读取
#[repr(C)]
#[derive(Default)]
#[allow(dead_code)]
struct BatteryInformation {
    capabilities: u32,
    technology: u8,
    reserved: [u8; 3],
    // 部分电池驱动会在 8..12 写入化学类型字符串（如 "LION"）
    chemistry: [u8; 4],
    designed_capacity: u32,
    full_charged_capacity: u32,
    default_alert1: u32,
    default_alert2: u32,
    critical_bias: u32,
    cycle_count: u32,
}

// 这些 Win32 符号在本 crate 其它模块里已有等价声明（签名写法略有差异），这里按本文件的
// ABI 需要单独声明，屏蔽跨模块声明冲突提示。
#[cfg(target_os = "windows")]
#[allow(clashing_extern_declarations)]
#[link(name = "setupapi")]
extern "system" {
    fn SetupDiGetClassDevsW(
        class_guid: *const Guid,
        enumerator: *const u16,
        hwnd_parent: *mut core::ffi::c_void,
        flags: u32,
    ) -> *mut core::ffi::c_void;
    fn SetupDiEnumDeviceInterfaces(
        device_info_set: *mut core::ffi::c_void,
        device_info_data: *const core::ffi::c_void,
        interface_class_guid: *const Guid,
        member_index: u32,
        device_interface_data: *mut SpDeviceInterfaceData,
    ) -> i32;
    fn SetupDiGetDeviceInterfaceDetailW(
        device_info_set: *mut core::ffi::c_void,
        device_interface_data: *const SpDeviceInterfaceData,
        device_interface_detail_data: *mut SpDeviceInterfaceDetailData,
        device_interface_detail_data_size: u32,
        required_size: *mut u32,
        device_info_data: *mut core::ffi::c_void,
    ) -> i32;
    fn SetupDiDestroyDeviceInfoList(device_info_set: *mut core::ffi::c_void) -> i32;
}

#[cfg(target_os = "windows")]
#[allow(clashing_extern_declarations)]
#[link(name = "kernel32")]
extern "system" {
    #[link_name = "CreateFileW"]
    fn bat_CreateFileW(
        file_name: *const u16,
        desired_access: u32,
        share_mode: u32,
        security_attributes: *mut core::ffi::c_void,
        creation_disposition: u32,
        flags_and_attributes: u32,
        template_file: *mut core::ffi::c_void,
    ) -> isize;
    #[link_name = "DeviceIoControl"]
    fn bat_DeviceIoControl(
        device: isize,
        io_control_code: u32,
        in_buffer: *const core::ffi::c_void,
        in_buffer_size: u32,
        out_buffer: *mut core::ffi::c_void,
        out_buffer_size: u32,
        bytes_returned: *mut u32,
        overlapped: *mut core::ffi::c_void,
    ) -> i32;
    #[link_name = "CloseHandle"]
    fn bat_CloseHandle(handle: isize) -> i32;
}

#[cfg(target_os = "windows")]
#[link(name = "powrprof")]
extern "system" {
    fn CallNtPowerInformation(
        information_level: u32,
        input_buffer: *mut core::ffi::c_void,
        input_buffer_length: u32,
        output_buffer: *mut core::ffi::c_void,
        output_buffer_length: u32,
    ) -> i32;
}

/// 读适配器类型（"圆口" / "Type-C" / "圆口+Type-C" / "未知"）
pub fn read_adapter_type() -> String {
    let raw = match wmi_ec::wmi_read_ec(wmi_ec::ADDR_POWER_STATUS) {
        Some(v) => v,
        None => return "未知".to_string(),
    };
    let has_round = (raw & wmi_ec::MASK_ADAPTER_ROUND) != 0;
    let has_type_c = (raw & wmi_ec::MASK_ADAPTER_TYPEC) != 0;
    match (has_round, has_type_c) {
        (true, true) => "圆口+Type-C".to_string(),
        (true, false) => "圆口".to_string(),
        (false, true) => "Type-C".to_string(),
        (false, false) => "未知".to_string(),
    }
}

/// 适配器实时瓦数编码的原始 EC 值（用于显示 "(EC 0xXX)"）
pub fn read_adapter_raw() -> Option<u8> {
    let primary = wmi_ec::wmi_read_ec(wmi_ec::ADDR_ADAPTER_WATTS).unwrap_or(0);
    if primary > 0 {
        return Some(primary);
    }
    wmi_ec::wmi_read_ec(wmi_ec::ADDR_ADAPTER_WATTS_ALT).filter(|v| *v > 0)
}

/// 圆口适配器额定功率编码原始值（用于显示/兜底）。
pub fn read_adapter_rated_raw() -> Option<u8> {
    wmi_ec::wmi_read_ec(wmi_ec::ADDR_ADAPTER_RATED_WATTS)
}

/// 圆口适配器额定功率（W）：ADDR_ADAPTER_RATED_WATTS 的 bit3~6 编码，未识别返回 None。
pub fn read_adapter_rated_watts() -> Option<u16> {
    let raw = wmi_ec::wmi_read_ec(wmi_ec::ADDR_ADAPTER_RATED_WATTS)?;
    let code = raw & 0x78;
    match code {
        0x00 => Some(330),
        0x08 => Some(230),
        0x10 => Some(180),
        0x18 => Some(150),
        0x20 => Some(120),
        0x28 => Some(90),
        0x30 => Some(65),
        0x38 => Some(40),
        0x40 => Some(280),
        0x48 => Some(210),
        0x50 => Some(250),
        0x58 => Some(420),
        _ => None,
    }
}

/// 连续读 3 次（间隔 100ms，末次不等待），取一致值；值 > 0 才算有效。
fn read_stable_watts(addr: u16) -> Option<u16> {
    let mut last: i32 = -1;
    let mut same = 0;
    for i in 0..3 {
        let value = wmi_ec::wmi_read_ec(addr).map(|v| v as i32).unwrap_or(-1);
        if value == last {
            same += 1;
        } else {
            last = value;
            same = 1;
        }
        if same >= 2 && last > 0 {
            return Some(last as u16);
        }
        if i < 2 {
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
    }
    None
}

/// 适配器瓦数（W）：ADDR_ADAPTER_WATTS 为主，读不到再读 ADDR_ADAPTER_WATTS_ALT；结果缓存 1.5 秒。
pub fn read_adapter_watts() -> Option<u16> {
    static CACHE: std::sync::OnceLock<std::sync::Mutex<(std::time::Instant, Option<u16>)>> =
        std::sync::OnceLock::new();
    let cache = CACHE.get_or_init(|| {
        std::sync::Mutex::new((std::time::Instant::now() - std::time::Duration::from_secs(10), None))
    });
    {
        let guard = cache.lock().unwrap_or_else(|e| e.into_inner());
        if guard.0.elapsed() < std::time::Duration::from_millis(1500) {
            return guard.1;
        }
    }
    let watts = read_stable_watts(wmi_ec::ADDR_ADAPTER_WATTS)
        .or_else(|| read_stable_watts(wmi_ec::ADDR_ADAPTER_WATTS_ALT));
    let mut guard = cache.lock().unwrap_or_else(|e| e.into_inner());
    *guard = (std::time::Instant::now(), watts);
    watts
}

#[cfg(target_os = "windows")]
fn battery_device_paths() -> Vec<Vec<u16>> {
    let mut paths = Vec::new();
    unsafe {
        let mut guid = GUID_DEVCLASS_BATTERY;
        let info_set = SetupDiGetClassDevsW(
            &mut guid,
            core::ptr::null(),
            core::ptr::null_mut(),
            DIGCF_PRESENT | DIGCF_DEVICEINTERFACE,
        );
        if info_set.is_null() || info_set as isize == -1 {
            return paths;
        }
        let mut index = 0u32;
        loop {
            let mut did = SpDeviceInterfaceData {
                cb_size: core::mem::size_of::<SpDeviceInterfaceData>() as u32,
                interface_class_guid: GUID_DEVCLASS_BATTERY,
                flags: 0,
                reserved: 0,
            };
            if SetupDiEnumDeviceInterfaces(
                info_set,
                core::ptr::null(),
                &mut guid,
                index,
                &mut did,
            ) == 0
            {
                break;
            }
            index += 1;

            let mut required: u32 = 0;
            let _ = SetupDiGetDeviceInterfaceDetailW(
                info_set,
                &mut did,
                core::ptr::null_mut(),
                0,
                &mut required,
                core::ptr::null_mut(),
            );
            let min_size = core::mem::size_of::<SpDeviceInterfaceDetailData>() as u32;
            if required < min_size {
                continue;
            }
            // Allocate u32-aligned backing storage to satisfy SpDeviceInterfaceDetailData alignment.
            let words = (required as usize).div_ceil(core::mem::size_of::<u32>());
            let mut buffer = vec![0u32; words];
            let detail = buffer.as_mut_ptr() as *mut SpDeviceInterfaceDetailData;
            #[cfg(target_pointer_width = "64")]
            let detail_cb_size: u32 = 8;
            #[cfg(target_pointer_width = "32")]
            let detail_cb_size: u32 = 6;
            (*detail).cb_size = detail_cb_size;
            if SetupDiGetDeviceInterfaceDetailW(
                info_set,
                &mut did,
                detail,
                required,
                core::ptr::null_mut(),
                core::ptr::null_mut(),
            ) == 0
            {
                continue;
            }
            let header_bytes = core::mem::offset_of!(SpDeviceInterfaceDetailData, device_path);
            let avail_u16 = (required as usize).saturating_sub(header_bytes) / core::mem::size_of::<u16>();
            let max_u16 = avail_u16.min(512);
            if max_u16 == 0 {
                continue;
            }
            let path_ptr = (*detail).device_path.as_ptr();
            let mut len = 0usize;
            while len < max_u16 && *path_ptr.add(len) != 0 {
                len += 1;
            }
            if len == max_u16 {
                continue;
            }
            paths.push(std::slice::from_raw_parts(path_ptr, len + 1).to_vec());
        }
        let _ = SetupDiDestroyDeviceInfoList(info_set);
    }
    paths
}

/// 系统电池状态（NtPowerInformation SystemBatteryState）
#[repr(C)]
#[derive(Default, Clone, Copy)]
#[allow(dead_code)]
struct SystemBatteryState {
    ac_on_line: u8,
    battery_present: u8,
    charging: u8,
    discharging: u8,
    spare: [u8; 3],
    tag: u8,
    max_capacity: u32,
    remaining_capacity: u32,
    rate: i32,
    estimated_time: u32,
    default_alert1: u32,
    default_alert2: u32,
}

/// 通过 SystemBatteryState 读取当前充放功率（mW，充电为正、放电为负）。
#[cfg(target_os = "windows")]
fn read_rate_via_nt_power_information() -> Option<f32> {
    const SYSTEM_BATTERY_STATE_LEVEL: u32 = 5;
    let mut state = SystemBatteryState::default();
    let size = core::mem::size_of::<SystemBatteryState>() as u32;
    let status = unsafe {
        CallNtPowerInformation(
            SYSTEM_BATTERY_STATE_LEVEL,
            core::ptr::null_mut(),
            0,
            &mut state as *mut SystemBatteryState as *mut core::ffi::c_void,
            size,
        )
    };
    if status != 0 || state.battery_present == 0 || state.rate == BATTERY_UNKNOWN_RATE {
        return None;
    }
    Some(((state.rate as f32 / 1000.0) * 10.0).round() / 10.0)
}

/// 读电池当前充放功率（W，充电为正、放电为负）；读不到返回 None。
#[cfg(target_os = "windows")]
pub fn read_battery_rate_watts() -> Option<f32> {
    for path in battery_device_paths() {
        unsafe {
            let handle = bat_CreateFileW(
                path.as_ptr(),
                GENERIC_READ,
                FILE_SHARE_READ_WRITE,
                core::ptr::null_mut(),
                OPEN_EXISTING,
                0,
                core::ptr::null_mut(),
            );
            if handle == -1 || handle == 0 {
                continue;
            }

            let mut tag: u32 = 0;
            let mut returned: u32 = 0;
            let wait_ms: u32 = 0;
            let tag_ok = bat_DeviceIoControl(
                handle,
                IOCTL_BATTERY_QUERY_TAG,
                &wait_ms as *const u32 as *const core::ffi::c_void,
                4,
                &mut tag as *mut u32 as *mut core::ffi::c_void,
                4,
                &mut returned,
                core::ptr::null_mut(),
            ) != 0;

            if tag_ok {
                let wait = BatteryWaitStatus {
                    tag,
                    timeout: 0,
                    power_state: 0,
                    low_capacity: BATTERY_UNKNOWN_CAPACITY,
                    high_capacity: BATTERY_UNKNOWN_CAPACITY,
                };
                let mut status = BatteryStatus::default();
                let status_ok = bat_DeviceIoControl(
                    handle,
                    IOCTL_BATTERY_QUERY_STATUS,
                    &wait as *const BatteryWaitStatus as *const core::ffi::c_void,
                    core::mem::size_of::<BatteryWaitStatus>() as u32,
                    &mut status as *mut BatteryStatus as *mut core::ffi::c_void,
                    core::mem::size_of::<BatteryStatus>() as u32,
                    &mut returned,
                    core::ptr::null_mut(),
                ) != 0;
                let _ = bat_CloseHandle(handle);
                if status_ok && status.rate != BATTERY_UNKNOWN_RATE {
                    // Rate 单位毫瓦；充电为正、放电为负，保留 1 位小数
                    let watts = status.rate as f32 / 1000.0;
                    return Some((watts * 10.0).round() / 10.0);
                }
                continue;
            }
            let _ = bat_CloseHandle(handle);
        }
    }
    read_rate_via_nt_power_information()
}

#[cfg(not(target_os = "windows"))]
pub fn read_battery_rate_watts() -> Option<f32> {
    None
}

/// 读电池循环次数：优先 EC 循环计数，读不到时用电池 IOCTL 与电源报告兜底。
/// 成功读到结果后缓存；失败不永久锁死 `None`，避免首次驱动未就绪导致整个会话无读数。
pub fn read_battery_cycle_count() -> Option<u32> {
    static CACHE: std::sync::Mutex<Option<u32>> = std::sync::Mutex::new(None);
    {
        let guard = CACHE.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(cached) = *guard {
            return Some(cached);
        }
    }

    let found = (|| {
        // EC ADDR_BATTERY_CYCLE_LOW 低字节 / ADDR_BATTERY_CYCLE_HIGH 高字节
        if let Some(low) = wmi_ec::wmi_read_ec(wmi_ec::ADDR_BATTERY_CYCLE_LOW) {
            let high = wmi_ec::wmi_read_ec(wmi_ec::ADDR_BATTERY_CYCLE_HIGH).unwrap_or(0);
            let value = ((high as u32) << 8) | (low as u32);
            if value > 0 && value < 100_000 {
                return Some(value);
            }
        }
        if let Some(c) = ioctl_battery_cycle_count() {
            if c < 100_000 {
                return Some(c);
            }
        }
        powercfg_battery_cycle_count()
    })();

    if let Some(val) = found {
        let mut guard = CACHE.lock().unwrap_or_else(|e| e.into_inner());
        *guard = Some(val);
    }
    found
}

fn powercfg_battery_cycle_count() -> Option<u32> {
    let tmp = std::env::temp_dir().join(format!(
        "openrevo-battery-report-{}.xml",
        std::process::id()
    ));
    let _ = std::fs::remove_file(&tmp);
    let mut cmd = std::process::Command::new("powercfg");
    cmd.args([
        "/batteryreport",
        "/xml",
        "/output",
        &tmp.to_string_lossy(),
    ]);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    let status = cmd.status().ok();
    let bytes = match std::fs::read(&tmp) {
        Ok(b) => b,
        Err(_) => {
            crate::log_warn!(
                "POWER_INPUT",
                "powercfg batteryreport failed: status={:?}, file missing",
                status
            );
            return None;
        }
    };
    let _ = std::fs::remove_file(&tmp);

    // 电源报告的 XML 可能是 UTF-8(BOM) 或 UTF-16LE，这里统一转成可搜索文本
    let text = if bytes.len() >= 2 && bytes[0] == 0xFF && bytes[1] == 0xFE {
        let units: Vec<u16> = bytes[2..]
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect();
        String::from_utf16_lossy(&units)
    } else {
        String::from_utf8_lossy(&bytes).into_owned()
    };

    let mut value = None;
    if let Some(pos) = text.find("CycleCount") {
        let tail = &text[pos + "CycleCount".len()..];
        if let Some(gt) = tail.find('>') {
            let num: String = tail[gt + 1..]
                .chars()
                .take_while(|c| c.is_ascii_digit())
                .collect();
            value = num.parse::<u32>().ok();
        }
    }
    crate::log_info!(
        "POWER_INPUT",
        "powercfg batteryreport: status={:?}, parsed cycle_count={:?}",
        status,
        value
    );
    value.filter(|v| *v > 0)
}

/// 读电池循环次数（Windows 电池信息 IOCTL）。
#[cfg(target_os = "windows")]
fn ioctl_battery_cycle_count() -> Option<u32> {
    for path in battery_device_paths() {
        unsafe {
            let handle = bat_CreateFileW(
                path.as_ptr(),
                GENERIC_READ,
                FILE_SHARE_READ_WRITE,
                core::ptr::null_mut(),
                OPEN_EXISTING,
                0,
                core::ptr::null_mut(),
            );
            if handle == -1 || handle == 0 {
                continue;
            }
            let mut tag: u32 = 0;
            let mut returned: u32 = 0;
            let wait_ms: u32 = 0;
            let tag_ok = bat_DeviceIoControl(
                handle,
                IOCTL_BATTERY_QUERY_TAG,
                &wait_ms as *const u32 as *const core::ffi::c_void,
                4,
                &mut tag as *mut u32 as *mut core::ffi::c_void,
                4,
                &mut returned,
                core::ptr::null_mut(),
            ) != 0;
            if tag_ok {
                let query = BatteryQueryInformation {
                    tag,
                    information_level: BATTERY_INFORMATION_LEVEL,
                    at_rate: 0,
                };
                let mut info = BatteryInformation::default();
                let ok = bat_DeviceIoControl(
                    handle,
                    IOCTL_BATTERY_QUERY_INFORMATION,
                    &query as *const BatteryQueryInformation as *const core::ffi::c_void,
                    core::mem::size_of::<BatteryQueryInformation>() as u32,
                    &mut info as *mut BatteryInformation as *mut core::ffi::c_void,
                    core::mem::size_of::<BatteryInformation>() as u32,
                    &mut returned,
                    core::ptr::null_mut(),
                ) != 0;
                let _ = bat_CloseHandle(handle);
                if ok && info.cycle_count < 100_000 {
                    return Some(info.cycle_count);
                }
                continue;
            }
            let _ = bat_CloseHandle(handle);
        }
    }
    None
}

#[cfg(not(target_os = "windows"))]
fn ioctl_battery_cycle_count() -> Option<u32> {
    None
}

/// 汇总供电输入信息
#[derive(Clone, Debug, Default)]
pub struct PowerInputInfo {
    pub adapter_type: String,
    pub adapter_raw: Option<u8>,
    pub adapter_watts: Option<u16>,
    pub battery_rate_watts: Option<f32>,
    pub battery_cycle_count: Option<u32>,
}

impl PowerInputInfo {
    /// 供电标题文案：设备语义（圆口 230W 显示为 230/240W 等）统一在 core 决定，
    /// 界面层只负责显示，不再出现 adapter_type / adapter_watts 的判断。
    pub fn adapter_text(&self) -> String {
        let Some(watts) = self.adapter_watts else {
            return String::new();
        };
        match self.adapter_type.as_str() {
            "Type-C" => format!("Type-C适配器 {}W", watts),
            "圆口+Type-C" => format!("圆口+Type-C {}W", watts),
            "圆口" if watts == 230 => "适配器 230/240W".to_string(),
            "圆口" => format!("适配器 {}W", watts),
            _ => format!("适配器 {}W", watts),
        }
    }
}

pub fn read_power_input() -> PowerInputInfo {
    // 只有供电类型字节能明确识别出圆口 / Type-C 时，才信任额定功率与电池充电功率；
    // 部分模具不提供 ADDR_POWER_STATUS / ADDR_ADAPTER_RATED_WATTS，读到的 0x00 不能当成 330W 适配器，
    // 此时全部返回未知，由界面回落到原「已连接电源适配器」文案。
    let adapter_type_raw = read_adapter_type();
    // 圆口：瓦数在 ADDR_ADAPTER_RATED_WATTS 的 bit3~6 编码；
    // Type-C：瓦数直接读 ADDR_ADAPTER_WATTS / ADDR_ADAPTER_WATTS_ALT（不同机型位置不同，取非 0）。
    let mut adapter_type = adapter_type_raw.clone();
    let (adapter_raw, adapter_watts) = if adapter_type_raw.contains("Type-C") {
        let watts = read_adapter_watts();
        (read_adapter_raw(), watts.or_else(read_adapter_rated_watts))
    } else if adapter_type_raw == "圆口" {
        (read_adapter_rated_raw(), read_adapter_rated_watts())
    } else {
        // 类型未知：只采信非 0 的实时 Type-C 瓦数，绝不把未实现机器的 0x00 误认作 330W 圆口适配器。
        let tc_watts = read_adapter_watts();
        if tc_watts.is_some() {
            adapter_type = "Type-C".to_string();
            (read_adapter_raw(), tc_watts)
        } else {
            (None, None)
        }
    };
    let battery_rate_watts = read_battery_rate_watts();
    let battery_cycle_count = read_battery_cycle_count();

    // 读数变化时记一条日志，便于实机确认适配器识别是否生效
    {
        static LAST: std::sync::Mutex<Option<(String, Option<u16>, Option<u32>)>> = std::sync::Mutex::new(None);
        let snapshot = (adapter_type.clone(), adapter_watts, battery_cycle_count);
        let mut guard = LAST.lock().unwrap_or_else(|e| e.into_inner());
        if guard.as_ref() != Some(&snapshot) {
            crate::log_info!(
                "BATTERY_INPUT",
                "power input: type={} raw={:?} watts={:?} rate={:?} cycles={:?}",
                adapter_type, adapter_raw, adapter_watts, battery_rate_watts, battery_cycle_count
            );
            *guard = Some(snapshot);
        }
    }

    PowerInputInfo {
        adapter_raw,
        adapter_type,
        adapter_watts,
        battery_rate_watts,
        battery_cycle_count,
    }
}