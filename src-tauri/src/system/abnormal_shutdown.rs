use crate::system::config::AppConfig;

const KERNEL_GENERAL_BOOT_QUERY: &str =
    "*[System[Provider[@Name='Microsoft-Windows-Kernel-General'] and EventID=12]]";
const KERNEL_BOOT_EVENT_QUERY: &str =
    "*[System[Provider[@Name='Microsoft-Windows-Kernel-Boot'] and EventID=20]]";
const UNEXPECTED_SHUTDOWN_EVENT_QUERY: &str = "*[System[((Provider[@Name='Microsoft-Windows-Kernel-Power'] and EventID=41) or (Provider[@Name='EventLog'] and EventID=6008))]]";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct KernelBootStatus {
    event_record_id: u64,
    last_shutdown_good: bool,
    source: &'static str,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RecoverySummary {
    pub event_record_id: u64,
    pub previous_mode: u8,
    pub resulting_mode: u8,
    pub turbo_oc_was_enabled: bool,
    pub needs_persist: bool,
}

fn xml_element_text<'a>(xml: &'a str, tag: &str) -> Option<&'a str> {
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    let start = xml.find(&open)? + open.len();
    let end = start + xml[start..].find(&close)?;
    Some(xml[start..end].trim())
}

fn xml_data_text<'a>(xml: &'a str, name: &str) -> Option<&'a str> {
    let mut search = xml;
    while let Some(offset) = search.find("<Data") {
        let after = &search[offset..];
        let tag_end = after.find('>')?;
        let tag_slice = &after[..=tag_end];
        let name_matches = tag_slice.contains(&format!("Name='{name}'"))
            || tag_slice.contains(&format!("Name=\"{name}\""))
            || tag_slice.contains(&format!("Name = '{name}'"))
            || tag_slice.contains(&format!("Name = \"{name}\""));
        let rest = &after[tag_end + 1..];
        if !name_matches {
            search = rest;
            continue;
        }
        if tag_slice.trim_end().ends_with("/>") {
            return Some("");
        }
        let end = rest.find("</Data>")?;
        return Some(rest[..end].trim());
    }
    None
}

fn xml_record_id(xml: &str) -> Option<u64> {
    xml_element_text(xml, "EventRecordID")?.parse().ok()
}

fn parse_kernel_boot_status(xml: &str) -> Option<KernelBootStatus> {
    let event_record_id = xml_record_id(xml)?;
    let last_shutdown_good = match xml_data_text(xml, "LastShutdownGood")?
        .to_ascii_lowercase()
        .as_str()
    {
        "true" | "1" => true,
        "false" | "0" => false,
        _ => return None,
    };
    Some(KernelBootStatus {
        event_record_id,
        last_shutdown_good,
        source: "Kernel-Boot Event 20",
    })
}

fn first_event_xml(xml: &str) -> Option<&str> {
    let start = xml.find("<Event ").or_else(|| xml.find("<Event>"))?;
    let close = start + xml[start..].find("</Event>")? + "</Event>".len();
    Some(&xml[start..close])
}

#[cfg(windows)]
fn query_system_event(query: &str) -> Result<String, String> {
    use std::os::windows::process::CommandExt;

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let query_arg = format!("/q:{query}");
    let output = std::process::Command::new("wevtutil.exe")
        .args([
            "qe",
            "System",
            query_arg.as_str(),
            "/rd:true",
            "/c:1",
            "/f:xml",
        ])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map_err(|e| format!("Failed to query Windows System Event Log: {e}"))?;

    if !output.status.success() {
        return Err(format!("wevtutil exited with status {}", output.status));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

#[cfg(windows)]
fn latest_kernel_boot_status() -> Result<KernelBootStatus, String> {
    let boot_xml = query_system_event(KERNEL_GENERAL_BOOT_QUERY)?;
    let boot_event = first_event_xml(&boot_xml)
        .ok_or_else(|| "Latest Kernel-General Event 12 was not found".to_string())?;
    let boot_record_id = xml_record_id(boot_event)
        .ok_or_else(|| "Kernel-General Event 12 omitted EventRecordID".to_string())?;

    let boot_status_xml = query_system_event(KERNEL_BOOT_EVENT_QUERY)?;
    if let Some(status_event) = first_event_xml(&boot_status_xml) {
        if xml_record_id(status_event).is_some_and(|record_id| record_id > boot_record_id) {
            return parse_kernel_boot_status(status_event)
                .ok_or_else(|| "Kernel-Boot Event 20 omitted expected status fields".to_string());
        }
    }

    // Fast Startup/resume paths may not emit Event 20. In that case use the
    // current session's Kernel-Power 41 / EventLog 6008 records as a fallback.
    let unexpected_xml = query_system_event(UNEXPECTED_SHUTDOWN_EVENT_QUERY)?;
    if let Some(unexpected_event) = first_event_xml(&unexpected_xml) {
        let event_record_id = xml_record_id(unexpected_event)
            .ok_or_else(|| "Unexpected-shutdown event omitted EventRecordID".to_string())?;
        if event_record_id > boot_record_id {
            return Ok(KernelBootStatus {
                event_record_id,
                last_shutdown_good: false,
                source: "Kernel-Power 41 / EventLog 6008",
            });
        }
    }

    // No current-session startup health or unexpected-shutdown event.
    Ok(KernelBootStatus {
        event_record_id: boot_record_id,
        last_shutdown_good: true,
        source: "Kernel-General Event 12 (no follow-up)",
    })
}

#[cfg(not(windows))]
fn latest_kernel_boot_status() -> Result<KernelBootStatus, String> {
    Err("Windows System Event Log is unavailable on this platform".to_string())
}

fn apply_recovery_policy(cfg: &mut AppConfig, event: KernelBootStatus) -> Option<RecoverySummary> {
    if event.last_shutdown_good {
        return None;
    }

    if event.event_record_id == cfg.last_recovered_kernel_boot_event_id {
        return cfg
            .abnormal_shutdown_warning_pending
            .then_some(RecoverySummary {
                event_record_id: event.event_record_id,
                previous_mode: cfg.power_mode,
                resulting_mode: cfg.power_mode,
                turbo_oc_was_enabled: false,
                needs_persist: false,
            });
    }

    let previous_mode = cfg.power_mode;
    let turbo_oc_was_enabled = cfg.turbo_oc_enabled;
    let mut resulting_mode = previous_mode;

    // Recovery is keyed to the event record ID so restarting OpenRevo during the
    // same Windows boot doesn't repeatedly reset user state or show the warning.
    cfg.last_recovered_kernel_boot_event_id = event.event_record_id;
    cfg.abnormal_shutdown_warning_pending = true;
    cfg.turbo_oc_enabled = false;

    if cfg.power_mode == 4 {
        cfg.power_mode = 2;
        cfg.power_mode_ac = 2;
        cfg.power_mode_battery = 2;
        resulting_mode = 2;
    } else {
        if cfg.power_mode_ac == 4 {
            cfg.power_mode_ac = 2;
        }
        if cfg.power_mode_battery == 4 {
            cfg.power_mode_battery = 2;
        }
    }

    Some(RecoverySummary {
        event_record_id: event.event_record_id,
        previous_mode,
        resulting_mode,
        turbo_oc_was_enabled,
        needs_persist: true,
    })
}

/// Check Windows' latest Kernel-Boot status before restoring saved hardware state.
/// Query errors fail open: they do not change any user configuration.
pub fn recover_after_unclean_shutdown() -> Option<RecoverySummary> {
    let event = match latest_kernel_boot_status() {
        Ok(event) => event,
        Err(error) => {
            crate::log_warn!(
                "POWER_RECOVERY",
                "Abnormal-shutdown check unavailable; preserving saved mode/OC: {}",
                error
            );
            return None;
        }
    };

    let mut cfg = crate::system::config::load_config();
    let Some(recovery) = apply_recovery_policy(&mut cfg, event) else {
        crate::log_info!(
            "POWER_RECOVERY",
            "{}: last_shutdown_good={}, record_id={}; no recovery required",
            event.source,
            event.last_shutdown_good,
            event.event_record_id,
        );
        return None;
    };

    if recovery.needs_persist {
        if let Err(error) = crate::system::config::try_save_config(&cfg) {
            crate::log_error!(
                "POWER_RECOVERY",
                "Failed to persist recovery config (event_record_id={}): {}; enforcing in-memory session override so revoked mode/OC will not be restored",
                recovery.event_record_id,
                error
            );
            crate::system::config::override_config_cache_for_session(&cfg);
        }
    }
    crate::log_warn!(
        "POWER_RECOVERY",
        "Detected unclean Windows shutdown via {} (event_record_id={}); turbo_oc_enabled {}->false, power_mode {}->{}",
        event.source,
        recovery.event_record_id,
        recovery.turbo_oc_was_enabled,
        recovery.previous_mode,
        recovery.resulting_mode,
    );
    Some(recovery)
}

pub fn mark_warning_delivered(event_record_id: u64) {
    let mut cfg = crate::system::config::load_config();
    if cfg.last_recovered_kernel_boot_event_id == event_record_id
        && cfg.abnormal_shutdown_warning_pending
    {
        cfg.abnormal_shutdown_warning_pending = false;
        crate::system::config::save_config(&cfg);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const GOOD_EVENT: &str = "<Event><System><EventRecordID>100</EventRecordID></System><EventData><Data Name='LastShutdownGood'>true</Data><Data Name='LastBootGood'>true</Data></EventData></Event>";
    const BAD_EVENT: &str = "<Event><System><EventRecordID>101</EventRecordID></System><EventData><Data Name='LastShutdownGood'>false</Data><Data Name='LastBootGood'>true</Data></EventData></Event>";

    #[test]
    fn parses_kernel_boot_health_event() {
        assert_eq!(
            parse_kernel_boot_status(GOOD_EVENT),
            Some(KernelBootStatus {
                event_record_id: 100,
                last_shutdown_good: true,
                source: "Kernel-Boot Event 20",
            })
        );
        assert_eq!(
            parse_kernel_boot_status(BAD_EVENT),
            Some(KernelBootStatus {
                event_record_id: 101,
                last_shutdown_good: false,
                source: "Kernel-Boot Event 20",
            })
        );
        assert_eq!(
            parse_kernel_boot_status(
                "<Event><System><EventRecordID>1</EventRecordID></System></Event>"
            ),
            None
        );
    }

    #[test]
    fn first_event_xml_handles_attributes_and_plain_tags() {
        let with_ns = "<Events><Event xmlns='http://schemas.microsoft.com/win/2004/08/events/event'><System><EventRecordID>42</EventRecordID></System></Event></Events>";
        assert!(first_event_xml(with_ns).unwrap().starts_with("<Event xmlns="));
        assert!(first_event_xml(GOOD_EVENT).unwrap().starts_with("<Event>"));
        assert_eq!(xml_data_text("<Data Name='Empty' />", "Empty"), Some(""));
    }

    #[test]
    fn clean_shutdown_preserves_configuration() {
        let mut cfg = AppConfig::default();
        cfg.power_mode = 3;
        cfg.turbo_oc_enabled = true;
        assert_eq!(
            apply_recovery_policy(&mut cfg, parse_kernel_boot_status(GOOD_EVENT).unwrap()),
            None
        );
        assert_eq!(cfg.power_mode, 3);
        assert!(cfg.turbo_oc_enabled);
    }

    #[test]
    fn unclean_shutdown_disables_turbo_oc_and_falls_back_from_custom_mode() {
        let mut cfg = AppConfig::default();
        cfg.power_mode = 4;
        cfg.power_mode_ac = 4;
        cfg.power_mode_battery = 4;
        cfg.turbo_oc_enabled = true;
        let recovery =
            apply_recovery_policy(&mut cfg, parse_kernel_boot_status(BAD_EVENT).unwrap()).unwrap();
        assert_eq!(recovery.previous_mode, 4);
        assert_eq!(recovery.resulting_mode, 2);
        assert!(recovery.turbo_oc_was_enabled);
        assert_eq!(cfg.power_mode, 2);
        assert_eq!(cfg.power_mode_ac, 2);
        assert_eq!(cfg.power_mode_battery, 2);
        assert!(!cfg.turbo_oc_enabled);
        assert_eq!(cfg.last_recovered_kernel_boot_event_id, 101);
    }

    #[test]
    fn same_unclean_boot_does_not_reapply_but_keeps_undelivered_warning() {
        let mut cfg = AppConfig::default();
        let event = parse_kernel_boot_status(BAD_EVENT).unwrap();
        let first = apply_recovery_policy(&mut cfg, event).unwrap();
        assert_eq!(first.resulting_mode, 2);

        // A restart before the OSD accepts the warning retries only the notice.
        let retry = apply_recovery_policy(&mut cfg, event).unwrap();
        assert_eq!(retry.event_record_id, 101);
        assert_eq!(cfg.last_recovered_kernel_boot_event_id, 101);
        assert!(!cfg.turbo_oc_enabled);

        cfg.abnormal_shutdown_warning_pending = false;
        assert!(apply_recovery_policy(&mut cfg, event).is_none());
    }
}
