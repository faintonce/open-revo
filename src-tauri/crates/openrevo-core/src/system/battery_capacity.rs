// OpenRevo Battery Capacity Basis Probe
//
// Windows reports battery percentage against `FullChargedCapacity`, while the ITE
// PMC2 charge limiter compares its thresholds against the battery designer's
// `DesignedCapacity`. On a healthy pack those two differ slightly; on a pack that
// still exceeds its design capacity (a new battery) the gap is significant.
//
// Example measured on MECHREVO Xingyao 14 (P916F-STX, ITE PMC2):
//   DesignedCapacity     = 74978 mWh
//   FullChargedCapacity  = 78579 mWh
//
// A limit written as T2=80 therefore stops charging at 0.80 * 74978 = 59982 mWh,
// which Windows renders as 59982 / 78579 = 76.3% -> the user sees "it stops at 77%".
//
// This module exposes both capacities so the PMC2 bridge can translate between the
// two bases in one place. Every lookup is cached because the pack capacities do not
// change while the machine runs.

use std::sync::OnceLock;

#[cfg(target_os = "windows")]
use std::os::windows::process::CommandExt;

/// Capacities reported by the battery firmware, in milliwatt-hours.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BatteryCapacityBasis {
    pub designed_mwh: u32,
    pub full_charged_mwh: u32,
}

impl BatteryCapacityBasis {
    /// Ratio used to convert a SYSTEM percentage into the EC's percentage basis.
    ///
    /// `system% = remaining / full`, `ec% = remaining / designed`,
    /// therefore `ec% = system% * full / designed`.
    pub fn system_to_ec_factor(&self) -> f64 {
        if self.designed_mwh == 0 {
            return 1.0;
        }
        self.full_charged_mwh as f64 / self.designed_mwh as f64
    }

    /// Convert a desired system-visible ceiling into the EC threshold percentage.
    pub fn system_limit_to_ec(&self, system_limit: u8) -> u8 {
        let scaled = (system_limit as f64) * self.system_to_ec_factor();
        (scaled.round() as i64).clamp(1, 100) as u8
    }

    /// Convert an EC threshold percentage back into the system-visible percentage.
    pub fn ec_limit_to_system(&self, ec_limit: u8) -> u8 {
        // A threshold of 100 (or above) means the controller no longer caps charging,
        // so it must read back as "full" rather than 100/factor.
        if ec_limit >= 100 {
            return 100;
        }
        let factor = self.system_to_ec_factor();
        if factor <= 0.0 {
            return ec_limit;
        }
        let scaled = (ec_limit as f64) / factor;
        (scaled.round() as i64).clamp(0, 100) as u8
    }

    /// True when the two bases differ enough to make a translation worthwhile.
    pub fn needs_translation(&self) -> bool {
        let factor = self.system_to_ec_factor();
        (factor - 1.0).abs() > 0.005
    }
}

static BASIS_CACHE: OnceLock<Option<BatteryCapacityBasis>> = OnceLock::new();

/// Returns the cached capacity basis, probing the battery firmware on first use.
/// `None` means the platform does not expose both capacities; callers must then
/// fall back to writing/reporting the raw percentage unchanged.
pub fn get_capacity_basis() -> Option<BatteryCapacityBasis> {
    *BASIS_CACHE.get_or_init(probe_capacity_basis)
}

#[cfg(target_os = "windows")]
fn probe_capacity_basis() -> Option<BatteryCapacityBasis> {
    let designed = query_wmi_u32("BatteryStaticData", "DesignedCapacity")?;
    let full = query_wmi_u32("BatteryFullChargedCapacity", "FullChargedCapacity")?;
    if designed == 0 || full == 0 {
        return None;
    }
    Some(BatteryCapacityBasis {
        designed_mwh: designed,
        full_charged_mwh: full,
    })
}

#[cfg(not(target_os = "windows"))]
fn probe_capacity_basis() -> Option<BatteryCapacityBasis> {
    None
}

/// Reads a single numeric property from a `root\WMI` battery class.
///
/// WMI is driven through `Get-WmiObject` in a hidden PowerShell child process
/// because `GetSystemPowerStatus` (used elsewhere for the live percentage) does not
/// expose capacities, and these classes are queried once per process lifetime. The
/// call is bounded by a timeout so a wedged WMI provider can never stall hardware
/// bring-up.
#[cfg(target_os = "windows")]
fn query_wmi_u32(class_name: &str, property: &str) -> Option<u32> {
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};

    const PROBE_TIMEOUT: Duration = Duration::from_secs(4);

    let script = format!(
        "$ErrorActionPreference='Stop';$v=(Get-WmiObject -Namespace root/WMI -Class {class_name} | Select-Object -First 1).{property};if($null -ne $v){{[Console]::Out.Write($v)}}"
    );

    let mut child = Command::new("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-Command", &script])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .creation_flags(0x08000000) // CREATE_NO_WINDOW
        .spawn()
        .ok()?;

    let started = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) => {
                if started.elapsed() > PROBE_TIMEOUT {
                    let _ = child.kill();
                    let _ = child.wait();
                    return None;
                }
                std::thread::sleep(Duration::from_millis(25));
            }
            Err(_) => {
                let _ = child.kill();
                return None;
            }
        }
    }

    let output = child.wait_with_output().ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&output.stdout);
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return None;
    }
    trimmed.parse::<u32>().ok().filter(|v| *v > 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn basis(designed: u32, full: u32) -> BatteryCapacityBasis {
        BatteryCapacityBasis {
            designed_mwh: designed,
            full_charged_mwh: full,
        }
    }

    #[test]
    fn equal_bases_are_identity() {
        let b = basis(80_000, 80_000);
        assert!(!b.needs_translation());
        for limit in [60u8, 80, 90, 100] {
            assert_eq!(b.system_limit_to_ec(limit), limit);
            assert_eq!(b.ec_limit_to_system(limit), limit);
        }
    }

    #[test]
    fn new_battery_scales_system_limit_upwards_for_ec() {
        // Measured on P916F-STX: full charge capacity exceeds the design capacity.
        let b = basis(74_978, 78_579);
        assert!(b.needs_translation());
        // 80% of the *system* basis needs a higher EC threshold so charging really
        // stops where Windows will show 80%.
        assert_eq!(b.system_limit_to_ec(80), 84);
        assert_eq!(b.system_limit_to_ec(90), 94);
        assert_eq!(b.system_limit_to_ec(92), 96);
        assert_eq!(b.system_limit_to_ec(100), 100);
    }

    #[test]
    fn ec_threshold_maps_back_to_system_percentage() {
        let b = basis(74_978, 78_579);
        // The user-reported symptom: T2=80 only reaches ~76% in Windows.
        assert_eq!(b.ec_limit_to_system(80), 76);
        // A translated threshold of 94 shows as 90% to the user.
        assert_eq!(b.ec_limit_to_system(94), 90);
        // 100 means "no cap" and must never be rendered as 95%.
        assert_eq!(b.ec_limit_to_system(100), 100);
    }

    #[test]
    fn conversion_round_trips_within_one_percent() {
        let b = basis(74_978, 78_579);
        // 95..=100 renders as "no cap" by design, so the round trip only holds for
        // ceilings below that boundary.
        for limit in 20u8..=94 {
            let ec = b.system_limit_to_ec(limit);
            let back = b.ec_limit_to_system(ec);
            assert!(
                (back as i32 - limit as i32).abs() <= 1,
                "round trip drifted for {limit}: ec={ec} back={back}"
            );
        }
    }

    #[test]
    fn degraded_battery_scales_down() {
        // A worn pack can hold less than its design capacity.
        let b = basis(80_000, 60_000);
        assert!(b.needs_translation());
        assert_eq!(b.system_limit_to_ec(80), 60);
        assert_eq!(b.ec_limit_to_system(60), 80);
    }

    #[test]
    fn zero_design_capacity_never_divides_by_zero() {
        let b = basis(0, 78_579);
        assert_eq!(b.system_to_ec_factor(), 1.0);
        assert_eq!(b.system_limit_to_ec(80), 80);
    }
}
