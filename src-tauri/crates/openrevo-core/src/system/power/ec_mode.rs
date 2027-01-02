use super::fan_table::{apply_fan_table_to_ec, apply_mode_fan_table, build_custom_fan_table};

/// Dispatches custom profile SPL/sPPT/Temp parameters and fan curve to declarative hardware (e.g. Baolongda MRID6/BM5235)
pub fn sync_custom_profile_to_declarative_hardware(profile: &crate::system::config::CustomProfileConfig) {
    if let Some(manifest) = crate::hal::declarative::load_matched_manifest() {
        if manifest.id.contains("bld") {
            let p1 = (profile.cpu_pl1_watts as u8).clamp(25, 120);
            let p2 = (profile.cpu_pl2_watts as u8).clamp(25, 140);
            let temp = (profile.cpu_temp_target as u8).clamp(70, 100);
            let _ = crate::hal::declarative::invoke_raw_mailbox(&[0, 251, 0, 23, 2, p1]);
            let _ = crate::hal::declarative::invoke_raw_mailbox(&[0, 251, 0, 23, 3, p2]);
            if profile.cpu_temp_target_enabled {
                let _ = crate::hal::declarative::invoke_raw_mailbox(&[0, 251, 0, 23, 4, temp]);
            }
            let fan_boost_active = crate::system::config::load_config().fan_boost;
            if profile.fan_isolated_output || profile.fan_curve_enabled {
                crate::driver::bld_driver_mgr::set_bld_fan_curve(
                    profile.cpu_fan_curve.clone(),
                    profile.gpu_fan_curve.clone(),
                    profile.fan_ramp_rate,
                    profile.fan_ramp_speed_ms,
                );
                crate::log_info!("EC_TUNING", "BLD synced custom fan curve to 1Hz heartbeat arbiter");
            } else if !fan_boost_active {
                crate::driver::bld_driver_mgr::restore_bld_fan_auto();
                crate::log_info!("EC_TUNING", "BLD restored fan auto policy (custom fan curve disabled)");
            }
            crate::log_info!("EC_TUNING", "BLD synced custom profile: SPL={}W, sPPT={}W, Temp={}°C", p1, p2, temp);
        }
    }
}

/// Replay GPU power state for the active power mode once asynchronous VBIOS limits become available.
pub fn replay_gpu_power_for_active_mode() {
    let cfg = crate::system::config::load_config();
    if !cfg.takeover_oem && crate::system::process::is_oem_service_running() {
        return;
    }
    if crate::system::power::status::is_thin_and_light_or_pure_igpu()
        || crate::hal::platform_probe::is_legacy_pascal_turing_tongfang()
        || !crate::driver::gpu_bridge::is_nvidia_dgpu_available()
    {
        return;
    }
    let is_tongfang_hardware = crate::driver::wmi_ec::is_acpi_driver_available()
        || crate::hal::platform_probe::is_tongfang_family()
        || crate::hal::declarative::load_matched_manifest()
            .map(|m| m.channels.values().any(|c| matches!(c, crate::hal::declarative::model_manifest::ChannelDef::AcpiIoctl { .. })))
            .unwrap_or(false);
    if !is_tongfang_hardware {
        return;
    }

    let gpu_caps = crate::driver::gpu_bridge::probe_gpu_tuning_capabilities();
    if !gpu_caps.supports_gpu_tuning || gpu_caps.is_pending {
        return;
    }

    let actuator = crate::system::actuator::UnifiedPowerActuator::global();
    let floor = gpu_caps.ctgp_floor_watts as u8;
    let max_base = gpu_caps.base_tgp_max_watts as u8;
    let max_offset = max_base.saturating_sub(floor);
    let max_db_cap = gpu_caps.max_db_watts.clamp(5, 35) as u8;

    match cfg.power_mode {
        1 => {
            let _ = actuator.apply_gpu_state(
                Some(false),
                Some(false),
                Some(0),
                Some(max_offset),
                "Post-Probe Office Mode Replay",
            );
        }
        2 => {
            let enable_db = cfg.balanced_gpu_dynamic_boost;
            let db = if enable_db { max_db_cap } else { 0 };
            let _ = actuator.apply_gpu_state(
                Some(false),
                Some(enable_db),
                Some(db),
                Some(max_offset),
                "Post-Probe Balanced Mode Replay",
            );
        }
        3 => {
            let _ = actuator.apply_gpu_state(
                Some(true),
                Some(true),
                Some(max_db_cap),
                Some(max_offset),
                "Post-Probe Turbo Mode Replay",
            );
        }
        4 => {
            let profile = crate::system::config::list_profiles()
                .into_iter()
                .find(|p| p.id == cfg.active_profile_id)
                .map(|p| p.profile)
                .unwrap_or(cfg.custom_profile);
            let target_db_watts = if profile.gpu_super_perf {
                max_db_cap
            } else {
                profile.gpu_db_watts.clamp(5, max_db_cap)
            };
            let target_db_en = profile.gpu_db_enabled || profile.gpu_super_perf;
            let target_offset = if profile.gpu_super_perf {
                max_offset
            } else if profile.gpu_ctgp_enabled && profile.gpu_ctgp_watts > 0 {
                profile.gpu_ctgp_watts.clamp(floor, max_base).saturating_sub(floor)
            } else {
                max_offset
            };
            let _ = actuator.apply_gpu_state(
                Some(profile.gpu_super_perf),
                Some(target_db_en),
                Some(target_db_watts),
                Some(target_offset),
                "Post-Probe Custom Mode Replay",
            );
        }
        _ => {}
    }
}

/// Set Physical Motherboard EC Hardware Registers
pub fn apply_ec_hardware_mode(ui_mode: u8) {
    // 0. If current driver is Declarative and DOES NOT use Tongfang ACPI kernel driver channel,
    // route performance mode application via HAL and avoid poking legacy registers.
    // If Tongfang ACPI hardware channel is available (both gaming laptops and Tongfang ultrabooks like Wujie 14X/15X),
    // we MUST proceed with writing native Tongfang EC registers (APExist, MODE_INDEX, TRIGGER_BYTE, etc.)!
    let is_tongfang_hardware = crate::driver::wmi_ec::is_acpi_driver_available()
        || crate::hal::platform_probe::is_tongfang_family()
        || crate::hal::declarative::load_matched_manifest()
            .map(|m| m.channels.values().any(|c| matches!(c, crate::hal::declarative::model_manifest::ChannelDef::AcpiIoctl { .. })))
            .unwrap_or(false);

    if !is_tongfang_hardware {
        let hw_mode = match ui_mode {
            1 => crate::hal::HardwarePowerMode::Office,
            2 => crate::hal::HardwarePowerMode::Balance,
            3 => crate::hal::HardwarePowerMode::Turbo,
            4 => crate::hal::HardwarePowerMode::Custom,
            _ => crate::hal::HardwarePowerMode::Balance,
        };
        let hal = crate::hal::get_hardware_driver();
        if let Err(e) = hal.set_performance_mode(hw_mode) {
            crate::log_warn!("POWER_MODE", "HAL set_performance_mode failed: {}", e);
        } else {
            crate::log_info!("POWER_MODE", "Successfully applied power mode via HAL ({:?})", hal.kind());
        }

        let cfg = crate::system::config::load_config();
        if ui_mode == 4 {
            sync_custom_profile_to_declarative_hardware(&cfg.custom_profile);
        } else if !cfg.fan_boost {
            crate::driver::bld_driver_mgr::restore_bld_fan_auto();
        }
        return;
    }

    use crate::driver::wmi_ec;

    crate::log_info!("POWER_MODE", "Writing EC hardware registers for UI mode {}...", ui_mode);

    // A. Assert APExist so motherboard grants control to userland
    if let Some(val) = wmi_ec::wmi_read_ec(wmi_ec::ADDR_AP_OEM_BYTE) {
        if (val & 0x01) == 0 {
            let ok = wmi_ec::wmi_write_ec(wmi_ec::ADDR_AP_OEM_BYTE, val | 0x01);
            crate::log_info!("POWER_MODE", "Assert APExist result: {}", ok);
        }
    }

    let _is_amd = crate::system::cpu_monitor::is_amd_cpu();
    let _factory_tcc = wmi_ec::wmi_read_ec(wmi_ec::ADDR_TURBO_TCC).unwrap_or(0);

    let cfg = crate::system::config::load_config();
    let fan_boost_active = cfg.fan_boost;

    // Direct routing for Legacy Pascal/Turing (10&20-Series) hardware:
    // Inverted mode codes (0: Gaming, 1: Office, 2: Turbo), dedicated trigger gate, and zero dynamic fan table poking.
    if crate::hal::platform_probe::is_legacy_pascal_turing_tongfang() {
        apply_legacy_pascal_turing_mode(ui_mode, fan_boost_active);
        return;
    }

    // Sanitize and align Fan Boost hardware state:
    // If user has NOT explicitly activated Fan Boost, ensure ADDR_FAN_BOOST_CLAMP bit 6 is cleared
    // so the fan returns to automatic EC curve control while strictly preserving Q-Key brightness bits.
    if !fan_boost_active {
        if let Some(v) = wmi_ec::wmi_read_ec(wmi_ec::ADDR_FAN_BOOST_CLAMP) {
            if (v & wmi_ec::FAN_BOOST_CLAMP_BIT) != 0 {
                wmi_ec::wmi_write_ec(wmi_ec::ADDR_FAN_BOOST_CLAMP, v & !wmi_ec::FAN_BOOST_CLAMP_BIT);
            }
        }
    }

    // Helper to read hardware factory presets with graceful fallback
    let _read_preset = |addr: u16, fallback: u8| -> u8 {
        match wmi_ec::wmi_read_ec(addr) {
            Some(val) if val > 0 && val < 255 => val,
            _ => fallback,
        }
    };

    // Helper to safely write EC ADDR_MODE_INDEX without corrupting Logo brightness (bits [7:5]) or Logo hardware support (bit 0)
    let set_ec_mode_index = |target_mode_code: u8| {
        let cur_mode = wmi_ec::wmi_read_ec(wmi_ec::ADDR_MODE_INDEX).unwrap_or(0);
        let br_bits = cur_mode & 0xE0;
        let is_ec_logo = crate::driver::ite_lighting::IteLightingManager::is_ec_logo_supported();
        let support_bit = if is_ec_logo { 0x01 } else { cur_mode & 0x01 };
        let mode_bits = target_mode_code & 0x1E;
        let new_mode = br_bits | mode_bits | support_bit;
        wmi_ec::wmi_write_ec(wmi_ec::ADDR_MODE_INDEX, new_mode);
    };

    let active_profile = crate::system::model_engine::get_active_profile();
    let user_presets = active_profile.as_ref().and_then(|p| p.presets.as_ref());
    let has_user_presets = user_presets.is_some();

    let is_gaming_chassis = !crate::hal::platform_probe::is_ultrabook();

    // On this Tongfang EC generation, the camera-cutoff register's Q-key white
    // override bit (0x40) is also the gate the firmware uses before honouring the
    // custom PL/TCC registers in Office/Balance/Turbo. Clearing it (as the native
    // factory branches do) makes the EC silently reload its ROM power table even
    // when ADDR_CUSTOM_MODE reads back 65. Keep it set only while user presets are
    // active on gaming chassis (matching Custom mode's ultrabook guard); the
    // native factory path still clears it.
    let prepare_custom_pl_gate = || {
        if has_user_presets && !is_gaming_chassis {
            return;
        }
        if let Some(v) = wmi_ec::wmi_read_ec(wmi_ec::ADDR_CAMERA_CUTOFF) {
            let next = if has_user_presets {
                v | wmi_ec::MASK_QKEY_WHITE_CAMERA_CUTOFF
            } else {
                v & !wmi_ec::MASK_QKEY_WHITE_CAMERA_CUTOFF
            };
            wmi_ec::wmi_write_ec(wmi_ec::ADDR_CAMERA_CUTOFF, next);
        }
    };

    // Verify and unconditionally re-assert the user preset latch after
    // fan/submode operations so a late EC/BIOS reset cannot leave factory
    // limits in effect. The gate bit, custom-mode flag and PL registers must
    // all survive the fan-table commit and (in Turbo) the BIOS turbo-submode
    // command. Logs WARN only when readback drift is actually observed.
    let verify_and_relatch_user_preset = |mode_code: u8,
                                           trigger_byte: u8,
                                           pl1: u16,
                                           pl2: u16,
                                           pl4: u16,
                                           tcc: u8,
                                           label: &str| {
        let (exp_pl1, exp_pl2, exp_pl4) = wmi_ec::compute_safe_pl_limits(pl1, pl2, pl4);
        let custom_mode = wmi_ec::wmi_read_ec(wmi_ec::ADDR_CUSTOM_MODE).unwrap_or(0);
        let camera_cutoff = wmi_ec::wmi_read_ec(wmi_ec::ADDR_CAMERA_CUTOFF).unwrap_or(0);
        let gate_ok = !is_gaming_chassis
            || (camera_cutoff & wmi_ec::MASK_QKEY_WHITE_CAMERA_CUTOFF) != 0;
        let got_pl1 = wmi_ec::wmi_read_ec(wmi_ec::ADDR_CUSTOM_PL1).unwrap_or(0);
        let got_pl2 = wmi_ec::wmi_read_ec(wmi_ec::ADDR_CUSTOM_PL2).unwrap_or(0);
        let got_pl4 = wmi_ec::wmi_read_ec(wmi_ec::ADDR_CUSTOM_PL4).unwrap_or(0);
        let drifted = custom_mode != 65
            || !gate_ok
            || got_pl1 != exp_pl1
            || got_pl2 != exp_pl2
            || got_pl4 != exp_pl4;

        if drifted {
            crate::log_warn!(
                "POWER_MODE",
                "{} preset latch drifted: custom_mode={} (want 65), camera_cutoff=0x{:02X} (want gate 0x{:02X}, gaming={}), PL={}/{}/{} (want {}/{}/{}); re-latching",
                label, custom_mode, camera_cutoff, wmi_ec::MASK_QKEY_WHITE_CAMERA_CUTOFF,
                is_gaming_chassis, got_pl1, got_pl2, got_pl4, exp_pl1, exp_pl2, exp_pl4
            );
        } else {
            crate::log_info!(
                "POWER_MODE",
                "{} preset latch verified (re-asserting for permanence): custom_mode=65, camera_cutoff=0x{:02X}, PL={}/{}/{}",
                label, camera_cutoff, exp_pl1, exp_pl2, exp_pl4
            );
        }

        let custom_ok = wmi_ec::set_custom_mode_ec(true);
        set_ec_mode_index(mode_code);
        let gate_write_ok = if is_gaming_chassis {
            wmi_ec::wmi_modify_ec_mask(
                wmi_ec::ADDR_CAMERA_CUTOFF,
                wmi_ec::MASK_QKEY_WHITE_CAMERA_CUTOFF,
                true,
            )
            .is_some()
        } else {
            true
        };
        let pl_ok = wmi_ec::set_custom_pl_limits(pl1, pl2, pl4);
        let tcc_ok = wmi_ec::apply_preset_tcc_adaptive(tcc);
        let cur_trig = wmi_ec::wmi_read_ec(wmi_ec::ADDR_TRIGGER_BYTE).unwrap_or(0);
        let trig_ok = wmi_ec::wmi_write_ec(
            wmi_ec::ADDR_TRIGGER_BYTE,
            (cur_trig & 0x10) | trigger_byte,
        );
        crate::log_info!(
            "POWER_MODE",
            "{} preset re-latched: custom_ok={}, gate_ok={}, pl_ok={}, tcc_ok={}, trig_ok={}",
            label, custom_ok, gate_write_ok, pl_ok, tcc_ok, trig_ok
        );
    };

    match ui_mode {
        1 => {
            // --- Office / Silent Mode (Green LED) ---
            // Clear Custom White LED override (preserve Bit 3 AC Recovery and Camera)
            if let Some(v) = wmi_ec::wmi_read_ec(wmi_ec::ADDR_AC_RECOVERY) {
                wmi_ec::wmi_write_ec(wmi_ec::ADDR_AC_RECOVERY, v & !wmi_ec::MASK_QKEY_WHITE_AC_RECOVERY);
            }
            prepare_custom_pl_gate();

            // Physical Mode & Chassis Q-Key LED: Office (0xA0 = low white / green)
            let base_clamp = 0xA0;
            let val_clamp = if fan_boost_active { base_clamp | wmi_ec::FAN_BOOST_CLAMP_BIT } else { base_clamp };
            wmi_ec::wmi_write_ec(wmi_ec::ADDR_FAN_BOOST_CLAMP, val_clamp);

            if has_user_presets {
                wmi_ec::set_custom_mode_ec(true);
            }
            // 1. EC Mode Index: 0x00 (Office Mode, preserves Logo brightness & support bit 0)
            set_ec_mode_index(0x00);
            // 2. Trigger Silent Mode via ADDR_TRIGGER_BYTE (preserve Bit 4 USB Charging)
            // For user presets, defer this trigger until after PL/TCC are written.
            if !has_user_presets {
                let cur_trig = wmi_ec::wmi_read_ec(wmi_ec::ADDR_TRIGGER_BYTE).unwrap_or(0);
                wmi_ec::wmi_write_ec(wmi_ec::ADDR_TRIGGER_BYTE, (cur_trig & 0x10) | 0x28);
            }
            // 3. Mark silent mode status
            wmi_ec::wmi_write_ec(wmi_ec::ADDR_TURBO_TRIGGER, 1);

            // 4. Dynamic/Configured CPU Power Limits:
            // GROUND TRUTH RULE: If user has NOT set custom user_presets, DO NOT write power limit registers!
            // Yield directly to EC firmware to read factory table for zero distortion.
            if let Some(p) = user_presets {
                let pl1 = p.office.pl1;
                let pl2 = p.office.pl2;
                let pl4 = p.office.pl4;
                let tcc = p.office.temp_offset;
                wmi_ec::set_custom_pl_limits(pl1, pl2, pl4);
                wmi_ec::apply_preset_tcc_adaptive(tcc);
                crate::log_info!("POWER_MODE", "Office Mode: User presets applied -> PL1={}W, PL2={}W, PL4={}W, TccOffset={}°C", pl1, pl2, pl4, tcc);
            } else {
                wmi_ec::set_cpu_temp_target(false, 95);
                crate::log_info!("POWER_MODE", "Office Mode: Yielding PL1/PL2/PL4 directly to EC native factory table. Zero manual override.");
            }

            if has_user_presets {
                let cur_trig = wmi_ec::wmi_read_ec(wmi_ec::ADDR_TRIGGER_BYTE).unwrap_or(0);
                wmi_ec::wmi_write_ec(wmi_ec::ADDR_TRIGGER_BYTE, (cur_trig & 0x10) | 0x28);
            }

            // 5. Dynamic GPU DB & TGP (Eco / Quiet Baseline)
            // Neutralize any GPU overclocking offsets ONLY if OpenRevo previously applied them
            if crate::driver::gpu_bridge::is_nvidia_dgpu_available() {
                let gpu = crate::driver::gpu_bridge::get_global_gpu();
                let (cur_core, cur_mem) = {
                    let g = gpu.lock();
                    (g.get_core_offset(), g.get_mem_offset())
                };
                if cur_core != 0 || cur_mem != 0 {
                    let _ = crate::driver::nvapi::reset_gpu_clock_offsets();
                    gpu.lock().set_clock_offsets(0, 0);
                    crate::log_info!("POWER_MODE", "Office Mode: Reverted previous OpenRevo GPU OC offsets to 0");
                } else {
                    crate::log_info!("POWER_MODE", "Office Mode: No active OpenRevo GPU OC, bypassing NVAPI clock reset.");
                }

                let gpu_caps = crate::driver::gpu_bridge::probe_gpu_tuning_capabilities();
                if gpu_caps.supports_gpu_tuning && !gpu_caps.is_pending {
                    let actuator = crate::system::actuator::UnifiedPowerActuator::global();
                    let floor = gpu_caps.ctgp_floor_watts as u8;
                    let max_base = gpu_caps.base_tgp_max_watts as u8;
                    let max_offset = max_base.saturating_sub(floor);
                    let _ = actuator.apply_gpu_state(
                        Some(false),
                        Some(false),
                        Some(0),
                        Some(max_offset),
                        "Office Mode Eco Baseline",
                    );
                } else if gpu_caps.is_pending {
                    crate::log_info!("POWER_MODE", "Office Mode: GPU capabilities pending, deferring EC GPU power write.");
                }
            }

            // 6. Fan Transition Speed (0x83 = enable smoothing filter at 300ms/0.5%)
            if !has_user_presets {
                wmi_ec::set_custom_mode_ec(false);
            }
            wmi_ec::wmi_write_ec(wmi_ec::ADDR_FAN_RAMP_RATE, 0x83);
            wmi_ec::set_fan_isolated_output(false);
            // 7. Apply Silent Fan Table
            if !crate::hal::is_legacy_pascal_turing_tongfang() {
                apply_mode_fan_table(1);
            }
            if let Some(p) = user_presets {
                verify_and_relatch_user_preset(
                    0x00, 0x28, p.office.pl1, p.office.pl2, p.office.pl4, p.office.temp_offset, "Office",
                );
            }
        }
        2 => {
            // --- Balance / Gaming Mode (Blue LED) ---
            // Clear Custom White LED override (preserve Bit 3 AC Recovery and Camera)
            if let Some(v) = wmi_ec::wmi_read_ec(wmi_ec::ADDR_AC_RECOVERY) {
                wmi_ec::wmi_write_ec(wmi_ec::ADDR_AC_RECOVERY, v & !wmi_ec::MASK_QKEY_WHITE_AC_RECOVERY);
            }
            prepare_custom_pl_gate();

            // Physical Mode & Chassis Q-Key LED: Balanced (0x00 = medium white / blue)
            let base_clamp = 0x00;
            let val_clamp = if fan_boost_active { base_clamp | wmi_ec::FAN_BOOST_CLAMP_BIT } else { base_clamp };
            wmi_ec::wmi_write_ec(wmi_ec::ADDR_FAN_BOOST_CLAMP, val_clamp);

            if has_user_presets {
                wmi_ec::set_custom_mode_ec(true);
            }
            // 1. EC Mode Index: 0x00 (Balance Mode, preserves Logo brightness & support bit 0)
            set_ec_mode_index(0x00);
            // 2. Clear Trigger Byte (preserve Bit 4 USB Charging)
            // For user presets, defer this trigger until after PL/TCC are written.
            if !has_user_presets {
                let cur_trig = wmi_ec::wmi_read_ec(wmi_ec::ADDR_TRIGGER_BYTE).unwrap_or(0);
                wmi_ec::wmi_write_ec(wmi_ec::ADDR_TRIGGER_BYTE, (cur_trig & 0x10) | 0x20);
            }
            // 3. Clear silent mode status
            wmi_ec::wmi_write_ec(wmi_ec::ADDR_TURBO_TRIGGER, 0);

            // 4. Dynamic/Configured CPU Power Limits:
            // GROUND TRUTH RULE: If user has NOT set custom user_presets, DO NOT write power limit registers!
            // Yield directly to EC firmware to read factory table for zero distortion.
            if let Some(p) = user_presets {
                let pl1 = p.balanced.pl1;
                let pl2 = p.balanced.pl2;
                let pl4 = p.balanced.pl4;
                let tcc = p.balanced.temp_offset;
                wmi_ec::set_custom_pl_limits(pl1, pl2, pl4);
                wmi_ec::apply_preset_tcc_adaptive(tcc);
                crate::log_info!("POWER_MODE", "Balanced Mode: User presets applied -> PL1={}W, PL2={}W, PL4={}W, TccOffset={}°C", pl1, pl2, pl4, tcc);
            } else {
                wmi_ec::set_cpu_temp_target(false, 95);
                crate::log_info!("POWER_MODE", "Balanced Mode: Yielding PL1/PL2/PL4 directly to EC native factory table. Zero manual override.");
            }

            if has_user_presets {
                let cur_trig = wmi_ec::wmi_read_ec(wmi_ec::ADDR_TRIGGER_BYTE).unwrap_or(0);
                wmi_ec::wmi_write_ec(wmi_ec::ADDR_TRIGGER_BYTE, (cur_trig & 0x10) | 0x20);
            }

            // 5. Dynamic GPU DB & TGP (Full factory Base TGP and DB capacity, discrete GPU only)
            // Neutralize any GPU overclocking offsets ONLY if OpenRevo previously applied them
            if crate::driver::gpu_bridge::is_nvidia_dgpu_available() {
                let gpu = crate::driver::gpu_bridge::get_global_gpu();
                let (cur_core, cur_mem) = {
                    let g = gpu.lock();
                    (g.get_core_offset(), g.get_mem_offset())
                };
                if cur_core != 0 || cur_mem != 0 {
                    let _ = crate::driver::nvapi::reset_gpu_clock_offsets();
                    gpu.lock().set_clock_offsets(0, 0);
                    crate::log_info!("POWER_MODE", "Balanced Mode: Reverted previous OpenRevo GPU OC offsets to 0");
                } else {
                    crate::log_info!("POWER_MODE", "Balanced Mode: No active OpenRevo GPU OC, bypassing NVAPI clock reset.");
                }

                let gpu_caps = crate::driver::gpu_bridge::probe_gpu_tuning_capabilities();
                if gpu_caps.supports_gpu_tuning && !gpu_caps.is_pending {
                    let actuator = crate::system::actuator::UnifiedPowerActuator::global();
                    let floor = gpu_caps.ctgp_floor_watts as u8;
                    let max_base = gpu_caps.base_tgp_max_watts as u8;
                    let max_offset = max_base.saturating_sub(floor);
                    let enable_db = cfg.balanced_gpu_dynamic_boost;
                    let db = if enable_db {
                        gpu_caps.max_db_watts.clamp(5, 35) as u8
                    } else {
                        0
                    };
                    let _ = actuator.apply_gpu_state(
                        Some(false),
                        Some(enable_db),
                        Some(db),
                        Some(max_offset),
                        if enable_db {
                            "Balanced Mode Factory Baseline (DB on)"
                        } else {
                            "Balanced Mode Base TGP (DB off)"
                        },
                    );
                } else if gpu_caps.is_pending {
                    crate::log_info!("POWER_MODE", "Balanced Mode: GPU capabilities pending, deferring EC GPU power write.");
                }
            }

            // 6. Fan Transition Speed (0x83 = enable smoothing filter at 300ms/0.5%)
            if !has_user_presets {
                wmi_ec::set_custom_mode_ec(false);
            }
            wmi_ec::wmi_write_ec(wmi_ec::ADDR_FAN_RAMP_RATE, 0x83);
            wmi_ec::set_fan_isolated_output(false);
            // 7. Apply Balanced Gaming Fan Table
            if !crate::hal::is_legacy_pascal_turing_tongfang() {
                apply_mode_fan_table(2);
            }
            if let Some(p) = user_presets {
                verify_and_relatch_user_preset(
                    0x00, 0x20, p.balanced.pl1, p.balanced.pl2, p.balanced.pl4, p.balanced.temp_offset, "Balanced",
                );
            }
        }
        3 => {
            // --- Beast / Turbo Mode (Red LED) ---
            // Clear Custom White LED override (preserve Bit 3 AC Recovery and Camera)
            if let Some(v) = wmi_ec::wmi_read_ec(wmi_ec::ADDR_AC_RECOVERY) {
                wmi_ec::wmi_write_ec(wmi_ec::ADDR_AC_RECOVERY, v & !wmi_ec::MASK_QKEY_WHITE_AC_RECOVERY);
            }
            prepare_custom_pl_gate();

            // Physical Mode & Chassis Q-Key LED: Turbo / Beast (0x10 = high white / red)
            let base_clamp = 0x10;
            let val_clamp = if fan_boost_active { base_clamp | wmi_ec::FAN_BOOST_CLAMP_BIT } else { base_clamp };
            wmi_ec::wmi_write_ec(wmi_ec::ADDR_FAN_BOOST_CLAMP, val_clamp);

            if has_user_presets {
                wmi_ec::set_custom_mode_ec(true);
            }
            // 1. EC Mode Index: 0x10 (Turbo Mode, preserves Logo brightness & support bit 0)
            set_ec_mode_index(0x10);
            // 2. Clear Trigger Byte (preserve Bit 4 USB Charging)
            // For user presets, defer this trigger until after PL/TCC are written.
            if !has_user_presets {
                let cur_trig = wmi_ec::wmi_read_ec(wmi_ec::ADDR_TRIGGER_BYTE).unwrap_or(0);
                wmi_ec::wmi_write_ec(wmi_ec::ADDR_TRIGGER_BYTE, (cur_trig & 0x10) | 0x20);
            }
            // 3. Clear silent mode status
            wmi_ec::wmi_write_ec(wmi_ec::ADDR_TURBO_TRIGGER, 0);

            // 4. Dynamic/Configured CPU Power Limits:
            // GROUND TRUTH RULE: If user has NOT set custom user_presets, DO NOT write power limit registers!
            // Yield directly to EC firmware to read factory table for zero distortion.
            if let Some(p) = user_presets {
                let pl1 = p.turbo.pl1;
                let pl2 = p.turbo.pl2;
                let pl4 = p.turbo.pl4;
                let tcc = p.turbo.temp_offset;
                wmi_ec::set_custom_pl_limits(pl1, pl2, pl4);
                wmi_ec::apply_preset_tcc_adaptive(tcc);
                crate::log_info!("POWER_MODE", "Turbo Mode: User presets applied -> PL1={}W, PL2={}W, PL4={}W, TccOffset={}°C", pl1, pl2, pl4, tcc);
            } else {
                wmi_ec::set_cpu_temp_target(false, 95);
                crate::log_info!("POWER_MODE", "Turbo Mode: Yielding PL1/PL2/PL4 directly to EC native factory table. Zero manual override.");
            }

            if has_user_presets {
                let cur_trig = wmi_ec::wmi_read_ec(wmi_ec::ADDR_TRIGGER_BYTE).unwrap_or(0);
                wmi_ec::wmi_write_ec(wmi_ec::ADDR_TRIGGER_BYTE, (cur_trig & 0x10) | 0x20);
            }

            // 5. Dynamic GPU DB & TGP (Full factory Base TGP and DB capacity, discrete GPU only)
            // Apply or reset GPU overclocking offsets based on turbo_oc_enabled
            if crate::driver::gpu_bridge::is_nvidia_dgpu_available() {
                let cfg = crate::system::config::load_config();
                let gpu = crate::driver::gpu_bridge::get_global_gpu();
                if cfg.turbo_oc_enabled {
                    let core = cfg.gpu_oc_core_mhz.clamp(0, 250);
                    let mem = cfg.gpu_oc_mem_mhz.clamp(0, 1000);
                    if let Err(e) = crate::driver::nvapi::set_gpu_clock_offsets(core, mem) {
                        crate::log_warn!("POWER_MODE", "Turbo Mode: Failed to apply GPU OC offsets ({}, {}): {}", core, mem, e);
                    } else {
                        gpu.lock().set_clock_offsets(core, mem);
                        crate::log_info!("POWER_MODE", "Turbo Mode: Applied GPU OC offsets: core=+{}MHz, mem=+{}MHz", core, mem);
                    }
                } else {
                    let (cur_core, cur_mem) = {
                        let g = gpu.lock();
                        (g.get_core_offset(), g.get_mem_offset())
                    };
                    if cur_core != 0 || cur_mem != 0 {
                        let _ = crate::driver::nvapi::reset_gpu_clock_offsets();
                        gpu.lock().set_clock_offsets(0, 0);
                        crate::log_info!("POWER_MODE", "Turbo Mode: Reset previous GPU OC offsets to 0");
                    } else {
                        crate::log_info!("POWER_MODE", "Turbo Mode: turbo_oc is OFF, bypassing GPU clock offset overrides.");
                    }
                }

                let gpu_caps = crate::driver::gpu_bridge::probe_gpu_tuning_capabilities();
                if gpu_caps.supports_gpu_tuning && !gpu_caps.is_pending {
                    let actuator = crate::system::actuator::UnifiedPowerActuator::global();
                    let db = gpu_caps.max_db_watts.clamp(5, 35) as u8;
                    let floor = gpu_caps.ctgp_floor_watts as u8;
                    let max_base = gpu_caps.base_tgp_max_watts as u8;
                    let max_offset = max_base.saturating_sub(floor);
                    let _ = actuator.apply_gpu_state(
                        Some(true),
                        Some(true),
                        Some(db),
                        Some(max_offset),
                        "Turbo Mode Full Assertion",
                    );
                } else if gpu_caps.is_pending {
                    crate::log_info!("POWER_MODE", "Turbo Mode: GPU capabilities pending, deferring EC GPU power write.");
                }
            }

            // 6. Fan Transition Speed: 0x00 (Zero latency instantaneous turbo fan response)
            if !has_user_presets {
                wmi_ec::set_custom_mode_ec(false);
            }
            wmi_ec::wmi_write_ec(wmi_ec::ADDR_FAN_RAMP_RATE, 0x00);
            wmi_ec::set_fan_isolated_output(false);
            // 7. Apply Turbo Fan Table
            if !crate::hal::is_legacy_pascal_turing_tongfang() {
                apply_mode_fan_table(3);
            }

            // 8. Apply Turbo Submode if supported
            if crate::system::power::turbo_submode::is_supported() {
                if let Err(e) = crate::system::power::turbo_submode::apply_silent(cfg.turbo_silent) {
                    crate::log_warn!("POWER_MODE", "turbo submode apply failed: {}", e);
                }
            }
            if let Some(p) = user_presets {
                verify_and_relatch_user_preset(
                    0x10, 0x20, p.turbo.pl1, p.turbo.pl2, p.turbo.pl4, p.turbo.temp_offset, "Turbo",
                );
            }
        }
        4 => {
            // --- Custom Mode (White LED & User Custom Profile) ---
            // A. Pre-apply Diagnostic EC Dump
            let pre_pwr_mode = wmi_ec::wmi_read_ec(wmi_ec::ADDR_MODE_INDEX).unwrap_or(0);
            let pre_fan_clamp = wmi_ec::wmi_read_ec(wmi_ec::ADDR_FAN_BOOST_CLAMP).unwrap_or(0);
            let pre_trigger_byte = wmi_ec::wmi_read_ec(wmi_ec::ADDR_TRIGGER_BYTE).unwrap_or(0);
            let pre_turbo_flag = wmi_ec::wmi_read_ec(wmi_ec::ADDR_TURBO_TRIGGER).unwrap_or(0);
            let pre_pl1 = wmi_ec::wmi_read_ec(wmi_ec::ADDR_CUSTOM_PL1).unwrap_or(0);
            let pre_pl2 = wmi_ec::wmi_read_ec(wmi_ec::ADDR_CUSTOM_PL2).unwrap_or(0);
            let pre_pl4 = wmi_ec::wmi_read_ec(wmi_ec::ADDR_CUSTOM_PL4).unwrap_or(0);
            let pre_tcc = wmi_ec::wmi_read_ec(wmi_ec::ADDR_CUSTOM_TCC).unwrap_or(0);
            let pre_db_ctrl = wmi_ec::wmi_read_ec(wmi_ec::ADDR_DB_CTRL1).unwrap_or(0);
            let pre_tgp_offset = wmi_ec::wmi_read_ec(wmi_ec::ADDR_TGP_OFFSET).unwrap_or(0);
            let pre_db_watts = wmi_ec::wmi_read_ec(wmi_ec::ADDR_GPU_DB_MAX).unwrap_or(0);
            let pre_power_status = wmi_ec::wmi_read_ec(wmi_ec::ADDR_POWER_STATUS).unwrap_or(0);

            crate::log_info!(
                "CUSTOM_TRACE",
                "=== [CUSTOM MODE APPLY] Pre-Apply EC Dump ===\n\
                 Mode=0x{:02X}, Trigger=0x{:02X}, Boost=0x{:02X}, Silent={}\n\
                 PL1={}W, PL2={}W, PL4={}W, Tcc=0x{:02X}\n\
                 DB_Ctrl=0x{:02X}, cTGP={}, DB_Watts={}W, PowerStatus=0x{:02X}",
                pre_pwr_mode, pre_trigger_byte, pre_fan_clamp, pre_turbo_flag,
                pre_pl1, pre_pl2, pre_pl4, pre_tcc,
                pre_db_ctrl, pre_tgp_offset, pre_db_watts, pre_power_status
            );

            // B. Power Gating Check: DC Round Socket or valid AC
            let is_dc_online = crate::system::power::status::is_dc_round_plugged_in();
            if !is_dc_online {
                crate::log_warn!(
                    "CUSTOM_TRACE",
                    "[WARNING: DC BARREL UNPLUGGED] PowerStatus=0x{:02X} (Bit0=0). Machine is running on Battery or Type-C PD ({}W). High-performance Custom Mode may trigger instant throttling!",
                    pre_power_status, (pre_power_status >> 1) & 0x1F
                );
            }

            // Physical Q-Key LED: Custom Mode (preserve Bit 3 AC Recovery) - Gaming laptops only
            if !crate::hal::platform_probe::is_ultrabook() {
                if let Some(v) = wmi_ec::wmi_read_ec(wmi_ec::ADDR_AC_RECOVERY) {
                    wmi_ec::wmi_write_ec(wmi_ec::ADDR_AC_RECOVERY, v | wmi_ec::MASK_QKEY_WHITE_AC_RECOVERY);
                } else {
                    wmi_ec::wmi_write_ec(wmi_ec::ADDR_AC_RECOVERY, wmi_ec::MASK_QKEY_WHITE_AC_RECOVERY);
                }
                if let Some(v) = wmi_ec::wmi_read_ec(wmi_ec::ADDR_CAMERA_CUTOFF) {
                    wmi_ec::wmi_write_ec(wmi_ec::ADDR_CAMERA_CUTOFF, v | wmi_ec::MASK_QKEY_WHITE_CAMERA_CUTOFF);
                } else {
                    wmi_ec::wmi_write_ec(wmi_ec::ADDR_CAMERA_CUTOFF, wmi_ec::MASK_QKEY_WHITE_CAMERA_CUTOFF);
                }
            }
            
            // Read saved user custom profile: prioritize matching active profile from list_profiles to avoid cache drift
            let cfg = crate::system::config::load_config();
            let profile = crate::system::config::list_profiles()
                .into_iter()
                .find(|p| p.id == cfg.active_profile_id)
                .map(|p| p.profile)
                .unwrap_or(cfg.custom_profile);

            crate::log_info!(
                "CUSTOM_TRACE",
                "Applying Profile Config: PL1={}W, PL2={}W, PL4={}W, TempTargetEn={}, TempTarget={}°C, SuperPerf={}, DB_En={}, DB_Watts={}W, FanRamp={}, FanIso={}",
                profile.cpu_pl1_watts, profile.cpu_pl2_watts, profile.cpu_pl4_watts,
                profile.cpu_temp_target_enabled, profile.cpu_temp_target,
                profile.gpu_super_perf, profile.gpu_db_enabled, profile.gpu_db_watts,
                profile.fan_ramp_rate, profile.fan_isolated_output
            );

            let gpu_caps = crate::driver::gpu_bridge::probe_gpu_tuning_capabilities();

            // 0. Explicitly assert Custom Mode hardware flag FIRST (ADDR_CUSTOM_MODE = 65)
            // CRITICAL: Must be asserted BEFORE writing ADDR_TRIGGER_BYTE or ADDR_MODE_INDEX!
            // If ADDR_CUSTOM_MODE is left at 64 (from previous Balance/Turbo mode) when TRIGGER_BYTE fires with
            // MODE_INDEX = 0x10, the EC firmware interprets it as factory Turbo mode and forcibly overwrites
            // custom PL1/PL2/PL4 with factory Turbo presets from ROM table!
            wmi_ec::set_custom_mode_ec(true);

            // Physical Mode & Super Performance:
            // - Super Performance (HWOC): Follows user preference (profile.gpu_super_perf).
            //   When enabled, unlocks GPU hardware overclocking via NVAPI.
            //   When disabled, resets GPU clock offsets to 0 and allows strict Dynamic Boost power budgeting.
            let cur_clamp = wmi_ec::wmi_read_ec(wmi_ec::ADDR_FAN_BOOST_CLAMP).unwrap_or(0);
            let super_bit = if gpu_caps.supports_gpu_tuning && profile.gpu_super_perf {
                wmi_ec::SUPER_PERF_BIT
            } else {
                0
            };
            let boost_bit = if fan_boost_active { wmi_ec::FAN_BOOST_CLAMP_BIT } else { 0 };
            let new_clamp = (cur_clamp & !(wmi_ec::FAN_BOOST_CLAMP_BIT | wmi_ec::SUPER_PERF_BIT)) | super_bit | boost_bit;
            wmi_ec::wmi_write_ec(wmi_ec::ADDR_FAN_BOOST_CLAMP, new_clamp);
            set_ec_mode_index(0x10);

            // Clear silent mode status
            wmi_ec::wmi_write_ec(wmi_ec::ADDR_TURBO_TRIGGER, 0);

            // Apply or reset GPU Clock Offsets via native NVAPI
            if gpu_caps.supports_gpu_tuning {
                if profile.gpu_super_perf {
                    if let Err(e) = crate::driver::nvapi::set_gpu_clock_offsets(
                        profile.gpu_core_offset_mhz,
                        profile.gpu_mem_offset_mhz,
                    ) {
                        crate::log_warn!("POWER_MODE", "Failed to apply GPU clock offsets: {}", e);
                    } else {
                        let gpu = crate::driver::gpu_bridge::get_global_gpu();
                        gpu.lock().set_clock_offsets(profile.gpu_core_offset_mhz, profile.gpu_mem_offset_mhz);
                    }
                } else {
                    // Critical Guard: When gpu_super_perf is disabled, do NOT touch or reset NVAPI clock offsets.
                    // This prevents wiping out external tuning tools (e.g. MSI Afterburner, GPU Curve Tuner plugin).
                    crate::log_info!("POWER_MODE", "Custom Mode: gpu_super_perf is OFF, bypassing GPU clock offset overrides.");
                }
            }

            // 1. CPU Power limits & Thermals
            let is_cpu_tuning_disabled = crate::hal::declarative::load_matched_manifest()
                .map(|m| m.capabilities.cpu_tuning_type.as_deref() == Some("none"))
                .unwrap_or(false);

            if is_cpu_tuning_disabled {
                wmi_ec::set_cpu_temp_target(false, 95);
                crate::log_info!("POWER_MODE", "Custom Mode: Ultrabook CPU tuning disabled in manifest. Yielding PL limits to EC native factory table (e.g. 65W).");
            } else {
                wmi_ec::set_custom_pl_limits(profile.cpu_pl1_watts, profile.cpu_pl2_watts, profile.cpu_pl4_watts);
                wmi_ec::set_cpu_temp_target(profile.cpu_temp_target_enabled, profile.cpu_temp_target);
            }

            // 2. GPU Power State: Atomically assert Base TGP, Dynamic Boost and cTGP via Unified Power Actuator
            // Strictly respects user's custom profile from config.json (DB enabled/disabled, Super Performance, etc.)
            // Never blindly writes 0x07 or overwrites user's disabled DB state!
            if gpu_caps.supports_gpu_tuning && !gpu_caps.is_pending {
                let actuator = crate::system::actuator::UnifiedPowerActuator::global();
                let max_db_cap = gpu_caps.max_db_watts.clamp(5, 35) as u8;
                let target_db_watts = if profile.gpu_super_perf {
                    max_db_cap
                } else {
                    profile.gpu_db_watts.clamp(5, max_db_cap)
                };

                let target_db_en = profile.gpu_db_enabled || profile.gpu_super_perf;

                let floor = gpu_caps.ctgp_floor_watts as u8;
                let max_base = gpu_caps.base_tgp_max_watts as u8;
                let target_offset = if profile.gpu_super_perf {
                    max_base.saturating_sub(floor)
                } else if profile.gpu_ctgp_enabled && profile.gpu_ctgp_watts > 0 {
                    profile.gpu_ctgp_watts.clamp(floor, max_base).saturating_sub(floor)
                } else {
                    max_base.saturating_sub(floor)
                };

                let _ = actuator.apply_gpu_state(
                    Some(profile.gpu_super_perf),
                    Some(target_db_en),
                    Some(target_db_watts),
                    Some(target_offset),
                    "Custom Mode Profile Truth",
                );
            } else if gpu_caps.is_pending {
                crate::log_info!("POWER_MODE", "Custom Mode: GPU capabilities pending, deferring EC GPU power write.");
            }

            // 3. Custom Mode Hardware Switch & Fan strategies / Sensitivity
            wmi_ec::set_fan_ramp_rate(profile.fan_ramp_rate, profile.fan_ramp_speed_ms);

            // 4. Hardware Trigger Latch: Assert Trigger Byte (preserve Bit 4 USB Charging)
            // Latch all CPU & GPU power/thermal configurations into EC/SMM state machine
            let cur_trig = wmi_ec::wmi_read_ec(wmi_ec::ADDR_TRIGGER_BYTE).unwrap_or(0);
            wmi_ec::wmi_write_ec(wmi_ec::ADDR_TRIGGER_BYTE, (cur_trig & 0x10) | 0x20);
            
            // 联动通道机型（无独显薄本）：manifest 声明 fan_independent_channels = false。
            // 这类机器没有可用的第二通道温度源（0x044F 恒为 0），一旦 0x07C5 bit7 被置起，
            // EC 会用 GPU 表驱动副扇，而 GPU 表永远停在第 0 档（duty 必须为 0x00），副扇从此不转。
            // 所以隔离位必须保持清除，两把扇都跟随 CPU 表。切模式 / 应用方案 / 唤醒恢复都会走这里，
            // 只在实时下发命令里清位是不够的。
            let linked_channels = !crate::hal::declarative::load_matched_manifest()
                .map(|m| m.capabilities.fan_independent_channels)
                .unwrap_or(true);

            // If custom fan isolated output / curve is enabled in profile, build and apply user curve; otherwise default to turbo fan table
            // If Fan Boost is active, do not latch curve into EC RAM to preserve full speed!
            if !fan_boost_active {
                // 单通道机型 UI 上没有「启用曲线」开关，面板里显示的那条曲线就是用户意图，
                // 所以这里把 linked_channels 也算作启用，避免切一次模式就退回固件表。
                if profile.fan_isolated_output || profile.fan_curve_enabled || linked_channels {
                    if crate::hal::is_legacy_pascal_turing_tongfang() {
                        crate::log_warn!("POWER_MODE", "Legacy Pascal/Turing chassis does not support RamFan1p5 RAM curve injection, bypassing to protect fan FSM");
                    } else {
                        // 独立通道机型：Assert ADDR_FAN_ISOLATED Bit 7（主副扇各走各的表）
                        // 联动通道机型：保持清除，副扇继续跟随 CPU 表
                        wmi_ec::set_fan_isolated_output(!linked_channels);

                        let (cpu_curve, gpu_curve) = if linked_channels {
                            (&profile.cpu_fan_curve, &profile.cpu_fan_curve)
                        } else {
                            (&profile.cpu_fan_curve, &profile.gpu_fan_curve)
                        };
                        let custom_table = build_custom_fan_table(cpu_curve, gpu_curve);
                        apply_fan_table_to_ec(&custom_table);

                        crate::log_info!(
                            "POWER_MODE",
                            "Custom Fan Curve Activated: CustomMode asserted, FanIsolated={} (linked_channels={}), ramp rate set, duties written to RAM",
                            !linked_channels,
                            linked_channels
                        );
                    }
                } else {
                    if !crate::hal::is_legacy_pascal_turing_tongfang() {
                        wmi_ec::set_fan_isolated_output(false);
                        apply_mode_fan_table(3);
                    }
                }
            } else {
                crate::log_info!("POWER_MODE", "Custom Mode: Fan Boost is active, skipping fan curve latch to preserve full fan boost speed");
            }

            if let Some(v) = wmi_ec::wmi_read_ec(wmi_ec::ADDR_BACKLIGHT_WHITE) {
                wmi_ec::wmi_write_ec(wmi_ec::ADDR_BACKLIGHT_WHITE, v & !0x10);
            }

            // Re-confirm White Q-Key LED post-latch to guarantee hardware latch permanence
            if let Some(v) = wmi_ec::wmi_read_ec(wmi_ec::ADDR_AC_RECOVERY) {
                wmi_ec::wmi_write_ec(wmi_ec::ADDR_AC_RECOVERY, v | wmi_ec::MASK_QKEY_WHITE_AC_RECOVERY);
            }
            if let Some(v) = wmi_ec::wmi_read_ec(wmi_ec::ADDR_CAMERA_CUTOFF) {
                wmi_ec::wmi_write_ec(wmi_ec::ADDR_CAMERA_CUTOFF, v | wmi_ec::MASK_QKEY_WHITE_CAMERA_CUTOFF);
            }

            crate::log_info!("POWER_MODE", "Custom Mode (Mode 4) successfully asserted with White Q-Key LED, 0x10 Turbo base & Trigger");
        }
        _ => {}
    }

    // Self-healing: if on legacy Pascal/Turing machine, verify and restore fan table
    wmi_ec::heal_legacy_fan_table_if_needed();

    // Hardware readback verification & Deep Telemetry
    let raw_mode_index = wmi_ec::wmi_read_ec(wmi_ec::ADDR_MODE_INDEX).unwrap_or(0);
    let raw_trigger_byte = wmi_ec::wmi_read_ec(wmi_ec::ADDR_TRIGGER_BYTE).unwrap_or(0);
    let raw_fan_clamp = wmi_ec::wmi_read_ec(wmi_ec::ADDR_FAN_BOOST_CLAMP).unwrap_or(0);
    let raw_turbo_flag = wmi_ec::wmi_read_ec(wmi_ec::ADDR_TURBO_TRIGGER).unwrap_or(0);
    let raw_custom_mode = wmi_ec::wmi_read_ec(wmi_ec::ADDR_CUSTOM_MODE).unwrap_or(0);
    let raw_pl1 = wmi_ec::wmi_read_ec(wmi_ec::ADDR_CUSTOM_PL1).unwrap_or(0);
    let raw_pl2 = wmi_ec::wmi_read_ec(wmi_ec::ADDR_CUSTOM_PL2).unwrap_or(0);
    let raw_pl4 = wmi_ec::wmi_read_ec(wmi_ec::ADDR_CUSTOM_PL4).unwrap_or(0);
    let raw_tcc = wmi_ec::wmi_read_ec(wmi_ec::ADDR_CUSTOM_TCC).unwrap_or(0);
    let raw_db_ctrl1 = wmi_ec::wmi_read_ec(wmi_ec::ADDR_DB_CTRL1).unwrap_or(0);
    let raw_tgp_offset = wmi_ec::wmi_read_ec(wmi_ec::ADDR_TGP_OFFSET).unwrap_or(0);
    let raw_db_watts1 = wmi_ec::wmi_read_ec(wmi_ec::ADDR_GPU_DB_MAX).unwrap_or(0);
    let raw_db_ctrl2 = wmi_ec::wmi_read_ec(wmi_ec::ADDR_DB_CTRL2).unwrap_or(0);
    let raw_db_watts2 = wmi_ec::wmi_read_ec(wmi_ec::ADDR_DB_WATTS2).unwrap_or(0);
    let raw_power_status = wmi_ec::wmi_read_ec(wmi_ec::ADDR_POWER_STATUS).unwrap_or(0);

    crate::log_info!(
        "POWER_MODE",
        "Hardware readback: ModeIndex=0x{:02X}, Trigger=0x{:02X}, CustomMode=0x{:02X}, PL1={}, TGP={}",
        raw_mode_index, raw_trigger_byte, raw_custom_mode, raw_pl1, raw_tgp_offset
    );

    if ui_mode == 4 {
        crate::log_info!(
            "CUSTOM_TRACE",
            "=== [CUSTOM MODE READBACK VERIFICATION] ===\n\
             Mode=0x{:02X}, Trigger=0x{:02X}, SuperPerf=0x{:02X}, Silent={}\n\
             PL1={}W, PL2={}W, PL4={}W, Tcc=0x{:02X}\n\
             DB_Ctrl1=0x{:02X}, cTGP={}, DB_Watts1={}W, DB_Ctrl2=0x{:02X}, DB_Watts2={}W\n\
             PowerStatus=0x{:02X} (DC_Online={})",
            raw_mode_index, raw_trigger_byte, raw_fan_clamp, raw_turbo_flag,
            raw_pl1, raw_pl2, raw_pl4, raw_tcc,
            raw_db_ctrl1, raw_tgp_offset, raw_db_watts1, raw_db_ctrl2, raw_db_watts2,
            raw_power_status, (raw_power_status & wmi_ec::POWER_STATUS_DC_JACK) != 0
        );

        // Sanity check checks
        if raw_pl4 > 0 && raw_pl2 > 0 && raw_pl4 < (raw_pl2 + 20) {
            crate::log_warn!(
                "CUSTOM_TRACE",
                "[CRITICAL ANOMALY] PL4 ({}W) has less than 20W buffer above PL2 ({}W)! CPU VRM will trip emergency clamp (locking CPU to 0.6GHz) under transient burst!",
                raw_pl4, raw_pl2
            );
        }
        let cfg = crate::system::config::load_config();
        if cfg.custom_profile.gpu_super_perf && (raw_fan_clamp & wmi_ec::SUPER_PERF_BIT) == 0 {
            crate::log_warn!(
                "CUSTOM_TRACE",
                "[CRITICAL ANOMALY] Super Performance requested but hardware clamp bit is 0!"
            );
        }
        if raw_turbo_flag != 0 {
            crate::log_warn!(
                "CUSTOM_TRACE",
                "[ANOMALY] SilentMode status is active ({})! EC may override CPU fan curves and power targets.",
                raw_turbo_flag
            );
        }
    }
}

/// Applies performance mode on Legacy Pascal/Turing (GTX 10-series / RTX 20-series) Tongfang laptops.
/// Uses inverted mode codes (0: Gaming/Balance, 1: Office, 2: Turbo) and pulses ADDR_TRIGGER_BYTE.
fn apply_legacy_pascal_turing_mode(ui_mode: u8, fan_boost_active: bool) {
    use crate::driver::wmi_ec;

    crate::log_info!("POWER_MODE", "Applying Legacy Pascal/Turing (10&20 Series) power mode {}...", ui_mode);

    // 1. Assert APExist so EC grants control
    if let Some(val) = wmi_ec::wmi_read_ec(wmi_ec::ADDR_AP_OEM_BYTE) {
        if (val & 0x01) == 0 {
            let ok = wmi_ec::wmi_write_ec(wmi_ec::ADDR_AP_OEM_BYTE, val | 0x01);
            crate::log_info!("POWER_MODE", "Legacy 10&20 Assert APExist result: {}", ok);
        }
    }

    // 2. Map UI Mode to Legacy EC Code:
    // Ground Truth from ECSpec.cs: FAN_GAMING_MODE = 0, FAN_OFFICE_MODE = 1, FAN_TURBO_MODE = 2
    let (legacy_code, trigger_val, silent_status) = match ui_mode {
        1 => (1u8, 0x28u8, 1u8),       // Office
        2 => (0u8, 0x20u8, 0u8),       // Balance / Gaming
        3 | 4 => (2u8, 0x20u8, 0u8),   // Turbo / Custom
        _ => (0u8, 0x20u8, 0u8),
    };

    // 3. Write ADDR_FAN_BOOST_CLAMP: lower 4 bits is mode, bit 6 (0x40) is FanBoost
    let clamp_val = if fan_boost_active {
        legacy_code | wmi_ec::FAN_BOOST_CLAMP_BIT
    } else {
        legacy_code
    };
    wmi_ec::wmi_write_ec(wmi_ec::ADDR_FAN_BOOST_CLAMP, clamp_val);

    // 4. Write Hardware Trigger Gate ADDR_TRIGGER_BYTE (preserve Bit 4 USB charge)
    let cur_trig = wmi_ec::wmi_read_ec(wmi_ec::ADDR_TRIGGER_BYTE).unwrap_or(0);
    wmi_ec::wmi_write_ec(wmi_ec::ADDR_TRIGGER_BYTE, (cur_trig & 0x10) | trigger_val);

    // 5. Silent mode flag (ADDR_TURBO_TRIGGER)
    wmi_ec::wmi_write_ec(wmi_ec::ADDR_TURBO_TRIGGER, silent_status);

    // 6. Optional: User presets for CPU PL1/PL2/PL4 if explicitly configured
    let active_profile = crate::system::model_engine::get_active_profile();
    let user_presets = active_profile.as_ref().and_then(|p| p.presets.as_ref());
    if let Some(p) = user_presets {
        let (pl1, pl2, pl4, tcc) = match ui_mode {
            1 => (p.office.pl1, p.office.pl2, p.office.pl4, p.office.temp_offset),
            2 => (p.balanced.pl1, p.balanced.pl2, p.balanced.pl4, p.balanced.temp_offset),
            _ => (p.turbo.pl1, p.turbo.pl2, p.turbo.pl4, p.turbo.temp_offset),
        };
        wmi_ec::set_custom_pl_limits(pl1, pl2, pl4);
        wmi_ec::apply_preset_tcc_adaptive(tcc);
        crate::log_info!("POWER_MODE", "Legacy 10&20 Presets applied -> PL1={}W, PL2={}W, PL4={}W, TccOffset={}°C", pl1, pl2, pl4, tcc);
    }

    // 7. GPU Overclocking via NVAPI if Turbo mode and enabled
    if crate::driver::gpu_bridge::is_nvidia_dgpu_available() {
        let cfg = crate::system::config::load_config();
        if (ui_mode == 3 || ui_mode == 4) && cfg.turbo_oc_enabled {
            let core = cfg.gpu_oc_core_mhz.clamp(0, 250);
            let mem = cfg.gpu_oc_mem_mhz.clamp(0, 1000);
            if let Err(e) = crate::driver::nvapi::set_gpu_clock_offsets(core, mem) {
                crate::log_warn!("POWER_MODE", "Legacy 10&20 Turbo: Failed to apply GPU OC offsets ({}, {}): {}", core, mem, e);
            } else {
                let gpu = crate::driver::gpu_bridge::get_global_gpu();
                gpu.lock().set_clock_offsets(core, mem);
            }
        } else {
            let _ = crate::driver::nvapi::reset_gpu_clock_offsets();
            let gpu = crate::driver::gpu_bridge::get_global_gpu();
            gpu.lock().set_clock_offsets(0, 0);
        }
    }
}
