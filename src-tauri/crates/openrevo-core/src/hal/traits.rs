// OpenRevo Hardware Abstraction Layer (HAL) Traits
// Decouples high-level UI & command logic from physical EC RAM / WMI / IOCTL primitives.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum HardwarePowerMode {
    Office = 1,
    Balance = 2,
    Turbo = 3,
    Custom = 4,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum BatteryHealthMode {
    LongLife = 1, // 100% capacity
    Balance = 2,  // 80% capacity
    Station = 3,  // 60% capacity
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum DeviceSwitchType {
    WinKeyLock,
    Touchpad,
    CameraPower,
    FnLock,
    AcPowerRecovery,
    PowerOffUsbCharge,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct BatteryLimitStatus {
    /// Raw EC lower threshold, in the EC's own percentage basis.
    pub t1: u8,
    /// Raw EC upper threshold, in the EC's own percentage basis.
    pub t2: u8,
    pub enabled: bool,
}

impl BatteryLimitStatus {
    pub fn effective_limit(&self) -> u8 {
        if self.enabled { self.t2 } else { 100 }
    }

    /// Upper ceiling expressed in the percentage scale Windows shows the user.
    ///
    /// The EC stores thresholds against the battery's DesignedCapacity while every
    /// UI percentage divides by FullChargedCapacity; on packs that exceed their
    /// design capacity the raw `t2` reads lower than the ceiling the user selected.
    pub fn effective_limit_system(&self) -> u8 {
        let ec_limit = self.effective_limit();
        match crate::system::battery_capacity::get_capacity_basis() {
            Some(basis) if basis.needs_translation() => basis.ec_limit_to_system(ec_limit),
            _ => ec_limit,
        }
    }

    /// Lower threshold expressed in the percentage scale Windows shows the user.
    pub fn t1_system(&self) -> u8 {
        match crate::system::battery_capacity::get_capacity_basis() {
            Some(basis) if basis.needs_translation() => basis.ec_limit_to_system(self.t1),
            _ => self.t1,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HardwareStatusSnapshot {
    pub power_mode: HardwarePowerMode,
    pub fan_boost: bool,
    pub battery_mode: BatteryHealthMode,
    pub cpu_fan_rpm: u16,
    pub gpu_fan_rpm: u16,
    pub win_key_locked: bool,
    pub usb_charge_active: bool,
    pub ac_recovery_active: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum HalError {
    DriverUnavailable(String),
    RegisterAccessFailed(String),
    UnsupportedModel(String),
    InvalidParameter(String),
    ConflictDetected(String),
}

impl std::fmt::Display for HalError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            HalError::DriverUnavailable(s) => write!(f, "Driver unavailable: {}", s),
            HalError::RegisterAccessFailed(s) => write!(f, "Register access failed: {}", s),
            HalError::UnsupportedModel(s) => write!(f, "Unsupported model: {}", s),
            HalError::InvalidParameter(s) => write!(f, "Invalid parameter: {}", s),
            HalError::ConflictDetected(s) => write!(f, "Conflict detected: {}", s),
        }
    }
}

impl std::error::Error for HalError {}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum DriverKind {
    TongfangAcpi,
    BitlandWmi,
    GenericWmi,
    Mock,
}

pub trait MechrevoHardwareHAL: Send + Sync {
    /// Set machine operating power profile (PL1/PL2, fan profiles, EC trigger)
    fn set_performance_mode(&self, mode: HardwarePowerMode) -> Result<(), HalError>;

    /// Set battery charging health management threshold
    fn set_battery_health(&self, mode: BatteryHealthMode) -> Result<(), HalError>;

    /// Set an arbitrary charge ceiling (1..100) when the platform supports raw thresholds.
    /// Default keeps backward compatibility by collapsing to the classic three modes.
    fn set_battery_limit_percent(&self, limit: u8) -> Result<(), HalError> {
        let mode = if limit >= 95 {
            BatteryHealthMode::LongLife
        } else if limit <= 65 {
            BatteryHealthMode::Station
        } else {
            BatteryHealthMode::Balance
        };
        self.set_battery_health(mode)
    }

    /// Read live charge-limit state when the platform exposes getters.
    fn get_battery_limit_status(&self) -> Option<BatteryLimitStatus> {
        None
    }

    /// Toggle hardware Fan Boost (max cold fan curve override)
    fn set_fan_boost(&self, active: bool) -> Result<(), HalError>;

    /// Toggle peripheral hardware switch
    fn set_device_switch(&self, switch: DeviceSwitchType, enable: bool) -> Result<(), HalError>;

    /// Read dual fan RPM (CPU, GPU)
    fn read_fan_rpm(&self) -> Result<(u16, u16), HalError>;

    /// Set monochrome keyboard backlight level (0..=3 or 0..=4)
    fn set_monochrome_backlight(&self, level: u8) -> Result<(), HalError> {
        let _ = level;
        Err(HalError::UnsupportedModel("Monochrome backlight not supported on this model".into()))
    }

    /// Read monochrome keyboard backlight level if supported by active driver
    fn get_monochrome_backlight(&self) -> Option<u8> {
        None
    }

    /// Query if underlying hardware driver/EC is accessible
    fn is_hardware_supported(&self) -> bool;
}

/// Universal Hardware Driver Provider Trait.
/// Represents a hardware communication backend for a specific laptop platform/ODM (Tongfang, Bitland, etc.).
pub trait HardwareDriver: MechrevoHardwareHAL + Send + Sync {
    /// Human-readable driver provider name (e.g. "Tongfang-ACPI", "Bitland-WMI")
    fn name(&self) -> &'static str;

    /// Specific driver architecture family
    fn kind(&self) -> DriverKind;

    /// Probe if current machine hardware matches and is supported by this driver
    fn probe(&self) -> bool;

    /// Read active performance mode
    fn get_performance_mode(&self) -> Result<HardwarePowerMode, HalError>;

    /// Read CPU package temperature in Celsius
    fn read_cpu_temp(&self) -> Result<u8, HalError>;

    /// Read active GPU MUX switch mode ("hybrid" / "dgpu" / "igpu")
    fn get_gpu_mux(&self) -> Result<String, HalError> {
        Err(HalError::UnsupportedModel("GPU MUX reading not implemented on this driver".into()))
    }

    /// Set discrete GPU MUX switch mode (Hybrid / Discrete-Only)
    fn set_gpu_mux(&self, discrete_only: bool) -> Result<(), HalError> {
        let _ = discrete_only;
        Err(HalError::UnsupportedModel("GPU MUX not implemented on this driver".into()))
    }

    /// Set single/multi-zone keyboard RGB color
    fn set_keyboard_rgb(&self, r: u8, g: u8, b: u8) -> Result<(), HalError> {
        let (_, _, _) = (r, g, b);
        Err(HalError::UnsupportedModel("Keyboard RGB not implemented on this driver".into()))
    }

    /// Set single/multi-zone keyboard effect mode (1=Static/Fixed, 2=Rainbow/Cyclic, etc.)
    fn set_keyboard_effect(&self, effect: u8, r: u8, g: u8, b: u8) -> Result<(), HalError> {
        let _ = effect;
        self.set_keyboard_rgb(r, g, b)
    }
}
