// OpenRevo - Single Atomic Actuator: Full-Power Architecture Pipeline
// Dedicated for Fixed Base TGP GPUs (e.g. RTX 4080L / 4090L @ 150W Base)
// Inviolable Rules:
// 1. Fixed-base modes use zero cTGP offset; supported Ampere Custom Super Performance uses cTGP only.
// 2. Ampere cTGP uses TPP=0; the existing DB path uses TPP=0xFF.
// 3. Firmware mirror registers are read-only.
// 4. Manual DB tuning clears Super Performance and restores remembered DB settings.

use crate::driver::wmi_ec::{
    self, ADDR_DB_CTRL1, ADDR_DB_FLAG1, ADDR_DB_WATTS1, ADDR_FAN_BOOST_CLAMP,
    ADDR_TGP_OFFSET, ADDR_TGP_OFFSET_READBACK, SUPER_PERF_BIT,
};

const POWER_CHANNEL_MASK: u8 = 0x07;
const CTGP_ONLY: u8 = 0x05;
const CTGP_TPP: u8 = 0;
const DB_TPP: u8 = 0xFF;
const CTGP_READBACK_ATTEMPTS: usize = 21;
const CTGP_READBACK_INTERVAL: std::time::Duration = std::time::Duration::from_millis(50);

/// Serializes multi-step Ampere cTGP read/write/latch/confirm/rollback sequences.
static EC_CTGP_TX_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// GM5AG0O's OEM performance-option contract. The TPP flag must be cleared
/// along with DB before the cTGP offset is latched.
fn write_ampere_ctgp_limits(
    offset: u8,
    mut write: impl FnMut(u16, u8) -> bool,
    mut read: impl FnMut(u16) -> Option<u8>,
    mut latch: impl FnMut() -> bool,
) -> bool {
    // Disable and latch DB before making the nonzero cTGP request.
    if !(1..=25).contains(&offset)
        || !write(ADDR_DB_WATTS1, 0)
        || !write(ADDR_DB_FLAG1, CTGP_TPP)
        || !latch()
    {
        return false;
    }
    if read(ADDR_DB_CTRL1).map(|ctrl| ctrl & POWER_CHANNEL_MASK) != Some(CTGP_ONLY)
        || read(ADDR_DB_WATTS1) != Some(0)
        || read(ADDR_DB_FLAG1) != Some(CTGP_TPP)
    {
        return false;
    }
    write(ADDR_TGP_OFFSET, offset) && latch()
}

fn ampere_ctgp_matches(offset: u8, mut read: impl FnMut(u16) -> Option<u8>) -> bool {
    read(ADDR_DB_CTRL1).map(|value| value & POWER_CHANNEL_MASK) == Some(CTGP_ONLY)
        && read(ADDR_DB_FLAG1) == Some(CTGP_TPP)
        && read(ADDR_DB_WATTS1) == Some(0)
        && read(ADDR_TGP_OFFSET) == Some(offset)
        && read(ADDR_TGP_OFFSET_READBACK) == Some(offset)
}

fn wait_for_ampere_ctgp(offset: u8, mut read: impl FnMut(u16) -> Option<u8>, mut delay: impl FnMut()) -> bool {
    for attempt in 0..CTGP_READBACK_ATTEMPTS {
        if attempt > 0 {
            delay();
        }
        if ampere_ctgp_matches(offset, &mut read) {
            return true;
        }
    }
    false
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct FullPowerStateTruth {
    pub super_perf: bool,
    pub db_enabled: bool,
    pub db_watts: u8,
    pub base_tgp: u16,
    pub expected_total_cap: u16,
}

pub struct FullPowerPipeline {
    base_tgp: u16,
    max_db_cap: u8,
    custom_ctgp_offset: u8,
    remembered_db_enabled: bool,
    remembered_db_watts: u8,
}

impl FullPowerPipeline {
    pub fn new(base_tgp: u16, max_db_cap: u8, custom_ctgp_offset: u8) -> Self {
        let base = if base_tgp > 0 { base_tgp } else { 150 };
        let max_db = if (1..=35).contains(&max_db_cap) { max_db_cap } else { 25 };

        // Read initial state from silicon to respect active hardware configuration
        let cur_ctrl = wmi_ec::wmi_read_ec(ADDR_DB_CTRL1).unwrap_or(0x07);
        let cur_target = wmi_ec::wmi_read_ec(ADDR_DB_WATTS1).unwrap_or(max_db);
        let db_en = (cur_ctrl & 0x02) != 0 && cur_target > 0;
        let db_val = if (max_db.min(5)..=max_db).contains(&cur_target) { cur_target } else { max_db };

        Self {
            base_tgp: base,
            max_db_cap: max_db,
            custom_ctgp_offset,
            remembered_db_enabled: db_en,
            remembered_db_watts: db_val,
        }
    }

    /// Read realtime ground truth directly from hardware registers
    pub fn read_live_truth(&self) -> FullPowerStateTruth {
        let clamp_raw = wmi_ec::wmi_read_ec(ADDR_FAN_BOOST_CLAMP).unwrap_or(0);
        let ctrl_raw = wmi_ec::wmi_read_ec(ADDR_DB_CTRL1).unwrap_or(0x07);
        let flag_raw = wmi_ec::wmi_read_ec(ADDR_DB_FLAG1).unwrap_or(0xFF);
        let watts_raw = wmi_ec::wmi_read_ec(ADDR_DB_WATTS1).unwrap_or(0);

        if self.custom_ctgp_offset > 0 && ctrl_raw & POWER_CHANNEL_MASK == CTGP_ONLY && watts_raw == 0 {
            if let Some(offset) = wmi_ec::wmi_read_ec(ADDR_TGP_OFFSET) {
                if (1..=self.custom_ctgp_offset).contains(&offset)
                    && ampere_ctgp_matches(offset, wmi_ec::wmi_read_ec)
                {
                    return self.ctgp_truth(offset);
                }
            }
        }
        let sp_active = (clamp_raw & SUPER_PERF_BIT) != 0;
        let db_active = (ctrl_raw & 0x02) != 0 && flag_raw == 0xFF && watts_raw > 0;
        let eff_db = if sp_active { self.max_db_cap } else if db_active { watts_raw } else { 0 };

        FullPowerStateTruth {
            super_perf: sp_active,
            db_enabled: db_active || sp_active,
            db_watts: eff_db,
            base_tgp: self.base_tgp,
            expected_total_cap: self.base_tgp + (eff_db as u16),
        }
    }

    fn ctgp_truth(&self, offset: u8) -> FullPowerStateTruth {
        let target = self.base_tgp + u16::from(offset);
        FullPowerStateTruth {
            super_perf: true,
            db_enabled: false,
            db_watts: 0,
            base_tgp: target,
            expected_total_cap: target,
        }
    }

    pub fn apply_custom(
        &mut self,
        super_perf: Option<bool>,
        db_enable: Option<bool>,
        db_watts: Option<u8>,
        label: &str,
    ) -> Result<FullPowerStateTruth, String> {
        if self.custom_ctgp_offset == 0 {
            return self.apply(super_perf, db_enable, db_watts, label);
        }
        if super_perf.is_none() && db_enable.is_none() && db_watts.is_none() {
            return Ok(self.read_live_truth());
        }
        if super_perf != Some(true) {
            let truth = self.apply(super_perf, db_enable, db_watts, label)?;
            if !wmi_ec::latch_custom_power_settings() {
                return Err("Failed to latch restored custom DB settings".into());
            }
            return Ok(truth);
        }

        // Remember the selected profile's DB settings in case cTGP is rejected.
        if let Some(enabled) = db_enable {
            self.remembered_db_enabled = enabled;
        }
        if let Some(watts) = db_watts {
            self.remembered_db_watts = watts.clamp(self.max_db_cap.min(5), self.max_db_cap);
        }

        let _tx = EC_CTGP_TX_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let offset = self.custom_ctgp_offset;
        let written = wmi_ec::wmi_modify_ec_mask(ADDR_FAN_BOOST_CLAMP, SUPER_PERF_BIT, false).is_some()
            && wmi_ec::wmi_modify_ec(ADDR_DB_CTRL1, |value| {
                (value & !POWER_CHANNEL_MASK) | CTGP_ONLY
            }).is_some()
            && write_ampere_ctgp_limits(
                offset,
                wmi_ec::wmi_write_ec,
                wmi_ec::wmi_read_ec,
                wmi_ec::latch_custom_power_settings,
            );

        if written && wait_for_ampere_ctgp(offset, wmi_ec::wmi_read_ec, || {
            std::thread::sleep(CTGP_READBACK_INTERVAL);
        }) {
            crate::log_info!("ACTUATOR", "Applied [{}]: EC confirmed cTGP offset +{}W, TPP=0, DB off", label, offset);
            return Ok(self.ctgp_truth(offset));
        }

        crate::log_warn!(
            "ACTUATOR",
            "[{}] cTGP +{}W was not confirmed; ctrl={:?}, offset={:?}, TPP={:?}, DB={:?}, CTWA={:?}",
            label, offset,
            wmi_ec::wmi_read_ec(ADDR_DB_CTRL1),
            wmi_ec::wmi_read_ec(ADDR_TGP_OFFSET),
            wmi_ec::wmi_read_ec(ADDR_DB_FLAG1),
            wmi_ec::wmi_read_ec(ADDR_DB_WATTS1),
            wmi_ec::wmi_read_ec(ADDR_TGP_OFFSET_READBACK),
        );
        self.apply(Some(false), None, None, "cTGP rollback")?;
        if !wmi_ec::latch_custom_power_settings() {
            return Err("cTGP failed and restored DB settings could not be latched".into());
        }
        Err("Custom Super Performance cTGP was not confirmed; saved DB settings restored".into())
    }

    /// Execute atomic power actuation on Full-Power physical bus
    pub fn apply(
        &mut self,
        super_perf: Option<bool>,
        db_enable: Option<bool>,
        db_watts: Option<u8>,
        label: &str,
    ) -> Result<FullPowerStateTruth, String> {
        // Clear any custom cTGP offset and restore the DB handshake before DB can be enabled.
        if self.custom_ctgp_offset > 0
            && (!wmi_ec::wmi_write_ec(ADDR_TGP_OFFSET, 0)
                || wmi_ec::wmi_read_ec(ADDR_TGP_OFFSET) != Some(0)
                || !wmi_ec::wmi_write_ec(ADDR_DB_FLAG1, DB_TPP)
                || wmi_ec::wmi_read_ec(ADDR_DB_FLAG1) != Some(DB_TPP))
        {
            return Err("Could not restore cTGP/DB source registers before enabling DB".into());
        }

        let clamp_prev = wmi_ec::wmi_read_ec(ADDR_FAN_BOOST_CLAMP).unwrap_or(0);
        let cur_sp = (clamp_prev & SUPER_PERF_BIT) != 0;

        // 1. Determine Target Super Performance State
        let target_sp = if let Some(sp) = super_perf {
            sp
        } else if db_enable.is_some() || db_watts.is_some() {
            // User manually touched DB controls: automatically ungate Super Performance (Bit 4 = 0)
            false
        } else {
            cur_sp
        };

        // 2. Update Super Performance bit if changed
        let clamp_next = if target_sp {
            clamp_prev | SUPER_PERF_BIT
        } else {
            clamp_prev & !SUPER_PERF_BIT
        };
        if clamp_next != clamp_prev {
            if wmi_ec::wmi_modify_ec_mask(ADDR_FAN_BOOST_CLAMP, SUPER_PERF_BIT, target_sp).is_none() {
                return Err("Failed to update Super Performance control bit".into());
            }
        }

        // 3. Determine Dynamic Boost Target
        let (eff_db_en, eff_db_val) = if target_sp {
            // Super Performance forces DB to maximum hardware ceiling (e.g. 25W -> 175W)
            (true, self.max_db_cap)
        } else {
            // Manual tuning mode: restore or update remembered setpoints
            if let Some(en) = db_enable {
                self.remembered_db_enabled = en;
            }
            if let Some(w) = db_watts {
                self.remembered_db_watts = w.clamp(self.max_db_cap.min(5), self.max_db_cap);
            }

            let val = if self.remembered_db_enabled {
                self.remembered_db_watts
            } else {
                0
            };
            (self.remembered_db_enabled, val)
        };

        // 4. Physical Bus Atomic Writes
        // Control byte: 0x07 = Enable DB, 0x05 = Disable DB
        let db_ctrl = if target_sp || eff_db_en { 0x07 } else { 0x05 };

        if (self.custom_ctgp_offset == 0
            && (!wmi_ec::wmi_write_ec(ADDR_TGP_OFFSET, 0)
                || !wmi_ec::wmi_write_ec(ADDR_DB_FLAG1, DB_TPP)))
            || !wmi_ec::wmi_write_ec(ADDR_DB_WATTS1, eff_db_val)
            || wmi_ec::wmi_modify_ec(ADDR_DB_CTRL1, |value| {
                (value & !POWER_CHANNEL_MASK) | db_ctrl
            }).is_none()
        {
            return Err("Failed to apply DB settings".into());
        }

        let total = self.base_tgp + (eff_db_val as u16);
        crate::log_info!(
            "ACTUATOR",
            "Applied [{}]: Full-Power Base={}W, DB={}W (En={}), SuperPerf={} -> Cap={}W",
            label, self.base_tgp, eff_db_val, eff_db_en, target_sp, total
        );

        Ok(FullPowerStateTruth {
            super_perf: target_sp,
            db_enabled: eff_db_en,
            db_watts: eff_db_val,
            base_tgp: self.base_tgp,
            expected_total_cap: total,
        })
    }

    /// Hard emergency unlock for Full-Power architecture (clears SuperPerf and re-arms 25W DB)
    pub fn emergency_unlock(&mut self) -> Result<FullPowerStateTruth, String> {
        self.remembered_db_enabled = true;
        self.remembered_db_watts = self.max_db_cap;
        self.apply(Some(false), Some(true), Some(self.max_db_cap), "Full-Power Emergency Unlock")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ampere_ctgp_clears_and_confirms_db_before_offset() {
        use std::cell::RefCell;

        let events = RefCell::new(Vec::new());
        let mut readings = [CTGP_ONLY, 0, CTGP_TPP].into_iter();
        assert!(write_ampere_ctgp_limits(
            25,
            |address, value| {
                events.borrow_mut().push(("write", address, value));
                true
            },
            |address| {
                let value = readings.next().unwrap();
                events.borrow_mut().push(("read", address, value));
                Some(value)
            },
            || {
                events.borrow_mut().push(("latch", 0, 0));
                true
            },
        ));
        assert_eq!(events.into_inner(), vec![
            ("write", ADDR_DB_WATTS1, 0),
            ("write", ADDR_DB_FLAG1, CTGP_TPP),
            ("latch", 0, 0),
            ("read", ADDR_DB_CTRL1, CTGP_ONLY),
            ("read", ADDR_DB_WATTS1, 0),
            ("read", ADDR_DB_FLAG1, CTGP_TPP),
            ("write", ADDR_TGP_OFFSET, 25),
            ("latch", 0, 0),
        ]);
        assert!(!write_ampere_ctgp_limits(26, |_, _| panic!("Out-of-range write"), |_| None, || true));
    }

    #[test]
    fn ampere_ctgp_does_not_write_offset_if_db_remains_active() {
        let mut writes = Vec::new();
        let mut readings = [CTGP_ONLY, 5, CTGP_TPP].into_iter();
        assert!(!write_ampere_ctgp_limits(
            25,
            |address, value| { writes.push((address, value)); true },
            |_| readings.next(),
            || true,
        ));
        assert_eq!(writes, vec![(ADDR_DB_WATTS1, 0), (ADDR_DB_FLAG1, CTGP_TPP)]);
    }

    #[test]
    fn ampere_ctgp_does_not_write_offset_if_tpp_write_fails() {
        let mut writes = Vec::new();
        assert!(!write_ampere_ctgp_limits(
            25,
            |address, value| { writes.push((address, value)); writes.len() < 2 },
            |_| panic!("Unexpected read"),
            || panic!("Unexpected latch"),
        ));
        assert_eq!(writes, vec![(ADDR_DB_WATTS1, 0), (ADDR_DB_FLAG1, CTGP_TPP)]);
    }

    #[test]
    fn ampere_ctgp_accepts_delayed_mirror_and_checks_all_source_registers() {
        if !crate::hal::vault::IS_PROPRIETARY_VAULT_LOADED {
            return;
        }
        let waits = std::cell::Cell::new(0);
        let tpp = std::cell::Cell::new(CTGP_TPP);
        let read = |address| match address {
            ADDR_DB_CTRL1 => Some(0x85),
            ADDR_DB_FLAG1 => Some(tpp.get()),
            ADDR_DB_WATTS1 => Some(0),
            ADDR_TGP_OFFSET => Some(25),
            ADDR_TGP_OFFSET_READBACK => Some(if waits.get() >= 7 { 25 } else { 0 }),
            _ => None,
        };
        assert!(wait_for_ampere_ctgp(25, read, || waits.set(waits.get() + 1)));
        assert_eq!(waits.get(), 7);
        tpp.set(DB_TPP);
        assert!(!ampere_ctgp_matches(25, read));
    }
}
