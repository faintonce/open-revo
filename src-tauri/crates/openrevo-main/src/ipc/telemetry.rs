use slint::ComponentHandle;
use crate::MainWindow;

pub fn handle(action: &str, val: &serde_json::Value, ui: &MainWindow) -> bool {
    if action != "telemetry" && action != "power_targets" {
        return false;
    }

    if let Some(ct) = val.get("cpu_temp").and_then(|v| v.as_i64()) {
        ui.set_cpu_temp(ct as i32);
    }
    if let Some(cm) = val.get("cpu_mhz").and_then(|v| v.as_i64()) {
        ui.set_cpu_mhz(cm as i32);
    }
    if let Some(cw) = val.get("cpu_watts_text").and_then(|v| v.as_str()) {
        ui.set_cpu_watts_text(cw.into());
    }
    if let Some(cu) = val.get("cpu_usage").and_then(|v| v.as_i64()) {
        ui.set_cpu_usage(cu as i32);
    }
    if let Some(cn) = val.get("cpu_name").and_then(|v| v.as_str()) {
        ui.set_cpu_name(cn.into());
    }

    if let Some(gt) = val.get("gpu_temp").and_then(|v| v.as_i64()) {
        ui.set_gpu_temp(gt as i32);
    }
    if let Some(gm) = val.get("gpu_mhz").and_then(|v| v.as_i64()) {
        ui.set_gpu_mhz(gm as i32);
    }
    if let Some(gw) = val.get("gpu_watts_text").and_then(|v| v.as_str()) {
        ui.set_gpu_watts_text(gw.into());
    }
    if let Some(gu) = val.get("gpu_usage").and_then(|v| v.as_i64()) {
        ui.set_gpu_usage(gu as i32);
    }
    if let Some(gn) = val.get("gpu_name").and_then(|v| v.as_str()) {
        ui.set_gpu_name(gn.into());
    }

    if let Some(cr) = val.get("cpu_rpm").and_then(|v| v.as_i64()) {
        ui.set_cpu_rpm(cr as i32);
    }
    if let Some(gr) = val.get("gpu_rpm").and_then(|v| v.as_i64()) {
        ui.set_gpu_rpm(gr as i32);
    }
    if let Some(lbl) = val.get("telemetry_total_label").and_then(|v| v.as_str()) {
        ui.set_telemetry_total_label(lbl.into());
    }
    if let Some(tw) = val.get("telemetry_total_watts").and_then(|v| v.as_str()) {
        ui.set_telemetry_total_watts(tw.into());
    }

    if let Some(vt) = val.get("vram_text").and_then(|v| v.as_str()) {
        ui.set_vram_text(vt.into());
    }
    if let Some(vm) = val.get("vram_mhz").and_then(|v| v.as_i64()) {
        ui.set_vram_mhz(vm as i32);
    }
    if let Some(vu) = val.get("vram_usage").and_then(|v| v.as_i64()) {
        ui.set_vram_usage(vu as i32);
    }
    if let Some(pm) = val.get("power_mode").and_then(|v| v.as_i64()) {
        ui.set_power_mode(pm as i32);
    }
    if let Some(pl1) = val.get("pl1_target").and_then(|v| v.as_i64()) {
        ui.set_pl1_target(pl1 as i32);
    }
    if let Some(tgp) = val.get("tgp_target").and_then(|v| v.as_i64()) {
        ui.set_tgp_target(tgp as i32);
    }
    if let Some(txt) = val.get("power_target_text").and_then(|v| v.as_str()) {
        ui.set_power_target_text(txt.into());
    }
    if let Some(fb) = val.get("fan_boost").and_then(|v| v.as_bool()) {
        ui.set_fan_boost(fb);
    }
    if let Some(bp) = val.get("battery_percent").and_then(|v| v.as_i64()) {
        ui.set_battery_percent(bp as i32);
    }
    if let Some(ac) = val.get("is_ac_online").and_then(|v| v.as_bool()) {
        ui.set_is_ac_online(ac);
    }
    if let Some(hz) = val.get("refresh_rate").and_then(|v| v.as_i64()) {
        ui.set_refresh_rate(hz as i32);
    }
    if let Some(mon) = val.get("monitor_name").and_then(|v| v.as_str()) {
        ui.set_monitor_name(mon.into());
    }
    super::update_refresh_rates(val, ui);
    if let Some(h) = val.get("has_secondary_monitor").and_then(|v| v.as_bool()) {
        ui.set_has_secondary_monitor(h);
    }
    if let Some(p) = val.get("primary_monitor_name").and_then(|v| v.as_str()) {
        ui.set_primary_monitor_name(p.into());
    }
    if let Some(s) = val.get("secondary_monitor_name").and_then(|v| v.as_str()) {
        ui.set_secondary_monitor_name(s.into());
    }
    if let Some(text) = val.get("custom_status_text").or_else(|| val.get("model_name")).and_then(|v| v.as_str()) {
        if !text.is_empty() {
            ui.set_custom_status_text(text.into());
        }
    }
    if let Some(oi) = val.get("oem_installed").and_then(|v| v.as_bool()) {
        ui.set_oem_installed(oi);
    }
    if let Some(orun) = val.get("oem_running").and_then(|v| v.as_bool()) {
        ui.set_oem_running(orun);
    }

    // Only a complete sensor frame can replace the UI's preview values.
    // Power targets and device identity can arrive independently.
    let telemetry = ui.global::<crate::AppTelemetry>();
    if action == "telemetry" && !telemetry.get_ready() {
        let numbers = [
            "cpu_temp", "cpu_mhz", "cpu_usage", "cpu_rpm",
            "gpu_temp", "gpu_mhz", "gpu_usage", "gpu_rpm", "vram_usage",
        ];
        let labels = ["cpu_watts_text", "gpu_watts_text", "vram_text"];
        if numbers.iter().all(|key| val[*key].is_i64())
            && labels.iter().all(|key| val[*key].is_string())
        {
            telemetry.set_ready(true);
        }
    }

    if ui.window().is_visible() {
        ui.set_redraw_tick(ui.get_redraw_tick().wrapping_add(1));
        ui.window().request_redraw();
    }

    true
}

