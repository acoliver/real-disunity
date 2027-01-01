use super::*;

fn launch(report_each_frame: bool) -> GpuLaunch {
    GpuLaunch {
        report_each_frame,
        ..GpuLaunch::default()
    }
}

#[test]
fn a_headless_launch_probes_dispatches_only_when_it_reports_each_frame() {
    let directory = tempfile::tempdir().unwrap();
    for report in [false, true] {
        let gpu = PlayerGpu::headless(directory.path(), &launch(report)).unwrap();
        assert_eq!(gpu.host().dispatch_probe(), report);
    }
}

#[test]
fn a_window_launch_probes_dispatches_only_when_it_reports_each_frame() {
    let directory = tempfile::tempdir().unwrap();
    for report in [false, true] {
        let (mut shared, options) = headless::shared([8, 4]);
        let mut source = SharedDevice {
            gpu: &mut shared,
            options: &options,
        };
        let gpu = PlayerGpu::shared(&mut source, directory.path(), &launch(report)).unwrap();
        assert_eq!(gpu.host().dispatch_probe(), report);
    }
}
