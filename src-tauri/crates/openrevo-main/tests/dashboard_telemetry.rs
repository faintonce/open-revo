use openrevo_main::{ipc::telemetry::handle, AppTelemetry, MainWindow};
use serde_json::json;
use slint::platform::{software_renderer::MinimalSoftwareWindow, Platform, WindowAdapter};
use slint::ComponentHandle;
use std::rc::Rc;

struct Headless;

impl Platform for Headless {
    fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, slint::PlatformError> {
        Ok(MinimalSoftwareWindow::new(Default::default()))
    }
}

#[test]
fn dashboard_waits_for_sensor_data_and_displays_real_zeroes() {
    slint::platform::set_platform(Box::new(Headless)).unwrap();
    let ui = MainWindow::new().unwrap();
    ui.set_is_expanded(true);
    ui.show().unwrap();
    ui.window().set_size(slint::PhysicalSize::new(1120, 760));
    let readings = ui.global::<AppTelemetry>();
    assert!(!readings.get_ready());
    assert_eq!(readings.invoke_reading(ui.get_cpu_temp()), "--");

    let mut frame = json!({
        "cpu_temp": 76, "cpu_mhz": 3680, "cpu_usage": 3, "cpu_watts_text": "54.8 W",
        "gpu_temp": 48, "gpu_mhz": 307, "gpu_usage": 0, "gpu_watts_text": "10.5 W",
        "cpu_rpm": 4677, "gpu_rpm": 0, "vram_text": "2.0 / 8.0 GB", "vram_usage": 24
    });
    handle("power_targets", &json!({"pl1_target": 145}), &ui);
    handle("telemetry", &json!({"cpu_name": "CPU", "cpu_temp": 76}), &ui);
    assert!(!readings.get_ready());
    let snapshot = || {
        // Keep the dashboard's alternating redraw backgrounds identical across samples.
        ui.set_redraw_tick(0);
        ui.window().take_snapshot().unwrap()
    };
    let pending = snapshot();

    // Changing the backing values must not reveal a partial frame or fill the VRAM bar.
    frame["gpu_rpm"] = json!(null);
    handle("telemetry", &frame, &ui);
    assert!(!readings.get_ready());
    assert!(pending.as_bytes() == snapshot().as_bytes());

    frame["gpu_rpm"] = json!(0);
    handle("telemetry", &frame, &ui);
    assert!(readings.get_ready());
    assert_eq!(readings.invoke_reading(ui.get_cpu_temp()), "76");
    assert_eq!(readings.invoke_reading(ui.get_gpu_usage()), "0");
    assert_eq!(readings.invoke_reading(ui.get_gpu_rpm()), "0");
    assert_eq!(ui.get_vram_text(), "2.0 / 8.0 GB");
    assert!(pending.as_bytes() != snapshot().as_bytes());

    handle("power_targets", &json!({"pl1_target": 75}), &ui);
    assert!(readings.get_ready());
    let reopened = MainWindow::new().unwrap();
    assert!(!reopened.global::<AppTelemetry>().get_ready());
}
