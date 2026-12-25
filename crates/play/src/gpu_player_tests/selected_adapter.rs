use super::selected_adapter_line;

#[test]
fn emits_complete_adapter_record_with_json_escaping() {
    let info = wgpu::AdapterInfo {
        name: "GPU \"λ\"\nname".to_owned(),
        vendor: 0x1002,
        device: 0x744c,
        device_type: wgpu::DeviceType::DiscreteGpu,
        device_pci_bus_id: "0000:03:00.0".to_owned(),
        driver: "driver\\name".to_owned(),
        driver_info: "info\tline".to_owned(),
        backend: wgpu::Backend::Vulkan,
        subgroup_min_size: 0,
        subgroup_max_size: 0,
        transient_saves_memory: None,
        limit_bucket: None,
    };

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
