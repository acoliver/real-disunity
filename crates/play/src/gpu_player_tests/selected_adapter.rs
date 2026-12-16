use super::selected_adapter_line;

fn info(
    name: &str,
    vendor: u32,
    device: u32,
    device_type: wgpu::DeviceType,
    device_pci_bus_id: &str,
    driver: &str,
    driver_info: &str,
) -> wgpu::AdapterInfo {
    wgpu::AdapterInfo {
        name: name.to_owned(),
        vendor,
        device,
        device_type,
        device_pci_bus_id: device_pci_bus_id.to_owned(),
        driver: driver.to_owned(),
        driver_info: driver_info.to_owned(),
        backend: wgpu::Backend::Vulkan,
        subgroup_min_size: 0,
        subgroup_max_size: 0,
        transient_saves_memory: None,
        limit_bucket: None,
    }
}

#[test]
fn emits_complete_adapter_record_with_json_escaping() {
    let info = info(
        "GPU \"λ\"\nname",
        0x1002,
        0x744c,
        wgpu::DeviceType::DiscreteGpu,
        "0000:03:00.0",
        "driver\\name",
        "info\tline",
    );

    let line = selected_adapter_line(&info);
    let json = line.strip_prefix("[gpu] selected_adapter=").unwrap();
    let record: serde_json::Value = serde_json::from_str(json).unwrap();

    assert_eq!(
        record,
        serde_json::json!({
            "name": "GPU \"λ\"\nname",
            "device_type": "DiscreteGpu",
            "backend": "Vulkan",
            "pid": std::process::id(),
            "vendor": 0x1002,
            "device": 0x744c,
            "device_pci_bus_id": "0000:03:00.0",
            "driver": "driver\\name",
            "driver_info": "info\tline",
        })
    );
    assert_eq!(line.lines().count(), 1);
}

#[test]
fn preserves_empty_adapter_strings() {
    let line = selected_adapter_line(&info(
        "CPU adapter",
        0,
        0,
        wgpu::DeviceType::Cpu,
        "",
        "",
        "",
    ));
    let json = line.strip_prefix("[gpu] selected_adapter=").unwrap();
    let record: serde_json::Value = serde_json::from_str(json).unwrap();

    assert_eq!(record["device_pci_bus_id"], "");
    assert_eq!(record["driver"], "");
    assert_eq!(record["driver_info"], "");
}
