//! How much memory the adapter has, read only where the platform publishes it without `unsafe`.
//!
//! wgpu exposes no heap sizes, and reaching the backend through `Adapter::as_hal` would need
//! `unsafe` code, which the workspace forbids. On Linux, DRM drivers that publish `mem_info_*`
//! (amdgpu) give the totals in sysfs under the PCI device that `AdapterInfo::device_pci_bus_id`
//! names. NVIDIA's proprietary driver publishes none of those files; there the total comes from
//! `nvidia-smi`, run as a child process, where it is installed. On macOS, integrated Apple GPUs
//! share system memory, so two thirds of `hw.memsize` is used as device-local memory. Elsewhere
//! the host may declare the sizes, or they stay unknown.
use std::path::Path;
use std::process::Command;

/// Device memory of one adapter, in bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AdapterMemory {
    /// Device-local memory: dedicated VRAM, or an integrated GPU's carve-out.
    pub device_local: u64,
    /// The part of `device_local` the host can map directly, when the source reports it.
    pub host_visible_device_local: Option<u64>,
    /// System memory the GPU can map (the DRM GTT), when the source reports it.
    pub host_mappable: Option<u64>,
    /// Where the sizes came from.
    pub source: AdapterMemorySource,
}

/// Where an [`AdapterMemory`] reading came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AdapterMemorySource {
    /// The host declared the sizes.
    Declared,
    /// Linux sysfs `mem_info_*` files of the adapter's PCI device.
    LinuxDrm,
    /// `nvidia-smi`'s `memory.total` for the adapter's PCI device (Linux, NVIDIA driver).
    NvidiaSmi,
    /// Two thirds of `hw.memsize` reported by `sysctl` for an integrated macOS GPU.
    MacOS,
}

/// Where Linux publishes PCI devices.
const PCI_DEVICES: &str = "/sys/bus/pci/devices";

/// The PCI vendor ID of NVIDIA.
const NVIDIA_VENDOR: u32 = 0x10de;

impl AdapterMemory {
    /// Sizes declared by the host, for platforms without a readable source or to override one.
    pub fn declared(device_local: u64) -> Self {
        Self {
            device_local,
            host_visible_device_local: None,
            host_mappable: None,
            source: AdapterMemorySource::Declared,
        }
    }

    /// Reads the adapter's memory where this platform publishes it, or `None`.
    pub fn probe(info: &wgpu::AdapterInfo) -> Option<Self> {
        if cfg!(target_os = "linux") {
            Self::from_pci_devices(Path::new(PCI_DEVICES), info)
                .or_else(|| Self::from_nvidia_smi(info))
        } else if cfg!(target_os = "macos") {
            Self::from_macos_sysctl(info)
        } else {
            None
        }
    }

    /// Reads `mem_info_*` from `root/<device_pci_bus_id>`, after checking that the directory's
    /// vendor and device IDs are the adapter's. `None` when the adapter names no bus ID, the
    /// IDs differ, or the driver publishes no VRAM total.
    pub fn from_pci_devices(root: &Path, info: &wgpu::AdapterInfo) -> Option<Self> {
        if info.device_pci_bus_id.is_empty() || info.device_pci_bus_id.contains(['/', '\\']) {
            return None;
        }
        let device = root.join(&info.device_pci_bus_id);
        let id = |name: &str| read_hex(&device.join(name));
        if id("vendor")? != info.vendor || id("device")? != info.device {
            return None;
        }
        let bytes = |name: &str| read_decimal(&device.join(name));
        Some(Self {
            device_local: bytes("mem_info_vram_total")?,
            host_visible_device_local: bytes("mem_info_vis_vram_total"),
            host_mappable: bytes("mem_info_gtt_total"),
            source: AdapterMemorySource::LinuxDrm,
        })
    }

    /// Asks `nvidia-smi` for the total memory of every NVIDIA GPU and keeps the one at
    /// `info.device_pci_bus_id`. The tool writes a bus ID with an eight-digit domain where wgpu
    /// writes four, so the two are compared as numbers. `None` for another vendor, a bus ID that
    /// is not one, no GPU at that address, or any failure to run the tool or read its answer,
    /// such as the tool not being installed.
    pub fn from_nvidia_smi(info: &wgpu::AdapterInfo) -> Option<Self> {
        if info.vendor != NVIDIA_VENDOR {
            return None;
        }
        let address = pci_address(&info.device_pci_bus_id)?;
        let output = Command::new("nvidia-smi")
            .args([
                "--query-gpu=pci.bus_id,memory.total",
                "--format=csv,noheader,nounits",
            ])
            .stdin(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .output()
            .ok()?;
        if !output.status.success() {
            return None;
        }
        let device_local = nvidia_smi_mib_at(std::str::from_utf8(&output.stdout).ok()?, address)?;
        Some(Self {
            device_local,
            host_visible_device_local: None,
            host_mappable: None,
            source: AdapterMemorySource::NvidiaSmi,
        })
    }

    /// Reads two thirds of `hw.memsize` for an integrated macOS GPU, or `None` on any failure.
    pub fn from_macos_sysctl(info: &wgpu::AdapterInfo) -> Option<Self> {
        if info.device_type != wgpu::DeviceType::IntegratedGpu {
            return None;
        }
        let output = Command::new("/usr/sbin/sysctl")
            .args(["-n", "hw.memsize"])
            .stdin(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .output()
            .ok()?;
        if !output.status.success() {
            return None;
        }
        let device_local = parse_macos_memory(std::str::from_utf8(&output.stdout).ok()?)?;
        Some(Self {
            device_local,
            host_visible_device_local: None,
            host_mappable: None,
            source: AdapterMemorySource::MacOS,
        })
    }
}

fn parse_macos_memory(text: &str) -> Option<u64> {
    let bytes = text.trim();
    if bytes.is_empty() || !bytes.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let total: u64 = bytes.parse().ok()?;
    if total == 0 {
        return None;
    }
    Some(total / 3 * 2 + total % 3 * 2 / 3)
}

fn read_hex(path: &Path) -> Option<u32> {
    let text = std::fs::read_to_string(path).ok()?;
    u32::from_str_radix(text.trim().trim_start_matches("0x"), 16).ok()
}

/// Bytes of the GPU at `address` in `nvidia-smi --query-gpu=pci.bus_id,memory.total
/// --format=csv,noheader,nounits` output, one `bus id, mebibytes` line per GPU.
///
/// `None` when no line names that address, or its size is not a positive whole number such as
/// `[N/A]`.
fn nvidia_smi_mib_at(text: &str, address: PciAddress) -> Option<u64> {
    let size = text.lines().find_map(|line| {
        let (bus_id, size) = line.split_once(',')?;
        (pci_address(bus_id.trim())? == address).then(|| size.trim())
    })?;
    if size.is_empty() || !size.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let mebibytes: u64 = size.parse().ok()?;
    if mebibytes == 0 {
        return None;
    }
    mebibytes.checked_mul(1 << 20)
}

/// A PCI address: domain, bus, device and function.
type PciAddress = (u32, u8, u8, u8);

/// The address of a PCI bus ID such as `0000:01:00.0` or `00000000:01:00.0`:
/// `domain:bus:device.function` in hexadecimal, with a four- to eight-digit domain.
fn pci_address(id: &str) -> Option<PciAddress> {
    let parts: Vec<&str> = id.split([':', '.']).collect();
    let field = |part: &str, len: std::ops::RangeInclusive<usize>| {
        let digits = len.contains(&part.len()) && part.bytes().all(|byte| byte.is_ascii_hexdigit());
        digits.then(|| u32::from_str_radix(part, 16).ok()).flatten()
    };
    let [domain, bus, device, function] = parts[..] else {
        return None;
    };
    Some((
        field(domain, 4..=8)?,
        u8::try_from(field(bus, 2..=2)?).ok()?,
        u8::try_from(field(device, 2..=2)?).ok()?,
        u8::try_from(field(function, 1..=1)?).ok()?,
    ))
}

fn read_decimal(path: &Path) -> Option<u64> {
    std::fs::read_to_string(path).ok()?.trim().parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    const BUS: &str = "0000:c6:00.0";

    fn info(vendor: u32, device: u32, bus: &str) -> wgpu::AdapterInfo {
        wgpu::AdapterInfo {
            name: "fixture".to_owned(),
            vendor,
            device,
            device_type: wgpu::DeviceType::IntegratedGpu,
            device_pci_bus_id: bus.to_owned(),
            driver: String::new(),
            driver_info: String::new(),
            backend: wgpu::Backend::Vulkan,
            subgroup_min_size: 0,
            subgroup_max_size: 0,
            transient_saves_memory: None,
            limit_bucket: None,
        }
    }

    /// A sysfs PCI device with the Radeon 780M's IDs and the files `files` names.
    fn fixture(files: &[(&str, &str)]) -> tempfile::TempDir {
        let root = tempfile::tempdir().unwrap();
        let device = root.path().join(BUS);
        std::fs::create_dir(&device).unwrap();
        for (name, text) in [("vendor", "0x1002\n"), ("device", "0x1900\n")]
            .iter()
            .chain(files)
        {
            std::fs::write(device.join(name), text).unwrap();
        }
        root
    }

    #[test]
    fn a_drm_device_reports_its_vram_visible_vram_and_gtt() {
        let root = fixture(&[
            ("mem_info_vram_total", "2147483648\n"),
            ("mem_info_vis_vram_total", "2147483648\n"),
            ("mem_info_gtt_total", "15651434496\n"),
        ]);
        let memory = AdapterMemory::from_pci_devices(root.path(), &info(0x1002, 0x1900, BUS));
        assert_eq!(
            memory,
            Some(AdapterMemory {
                device_local: 2_147_483_648,
                host_visible_device_local: Some(2_147_483_648),
                host_mappable: Some(15_651_434_496),
                source: AdapterMemorySource::LinuxDrm,
            })
        );
    }

    #[test]
    fn optional_totals_may_be_missing_but_vram_may_not() {
        let root = fixture(&[("mem_info_vram_total", "1024")]);
        let memory = AdapterMemory::from_pci_devices(root.path(), &info(0x1002, 0x1900, BUS));
        assert_eq!(
            memory.map(|m| (m.device_local, m.host_mappable)),
            Some((1024, None))
        );
        let root = fixture(&[("mem_info_gtt_total", "1024")]);
        assert_eq!(
            AdapterMemory::from_pci_devices(root.path(), &info(0x1002, 0x1900, BUS)),
            None
        );
    }

    #[test]
    fn another_device_at_the_bus_id_or_a_missing_bus_id_reads_nothing() {
        let root = fixture(&[("mem_info_vram_total", "1024")]);
        for adapter in [
            info(0x10de, 0x1900, BUS),
            info(0x1002, 0x15bf, BUS),
            info(0x1002, 0x1900, ""),
            info(0x1002, 0x1900, "0000:00:02.0"),
            info(0x1002, 0x1900, "../0000:c6:00.0"),
        ] {
            assert_eq!(AdapterMemory::from_pci_devices(root.path(), &adapter), None);
        }
    }

    const P2000: PciAddress = (0, 0x65, 0, 0);

    #[test]
    fn nvidia_smi_reports_the_mebibytes_of_the_gpu_at_the_adapters_address() {
        let one = "00000000:65:00.0, 5120\n";
        assert_eq!(nvidia_smi_mib_at(one, P2000), Some(5120 << 20));
        let two = "00000000:17:00.0, 24576\r\n00000000:65:00.0, 5120\r\n";
        assert_eq!(nvidia_smi_mib_at(two, P2000), Some(5120 << 20));
        assert_eq!(nvidia_smi_mib_at(two, (0, 0x17, 0, 0)), Some(24576 << 20));
    }

    #[test]
    fn nvidia_smi_output_without_a_size_for_the_address_reads_nothing() {
        for text in [
            "",
            "\n",
            "garbage\n",
            "5120\n",
            "00000000:17:00.0, 24576\n",
            "00000000:65:00.0, [N/A]\n",
            "00000000:65:00.0, [Not Supported]",
            "00000000:65:00.0, -5\n",
            "00000000:65:00.0, 5120 MiB\n",
            "00000000:65:00.0, 0\n",
            "00000000:65:00.0, \n",
            "00000000:65:00.0, 99999999999999999999\n",
        ] {
            assert_eq!(nvidia_smi_mib_at(text, P2000), None, "{text:?}");
        }
    }

    #[test]
    fn bus_ids_with_four_and_eight_digit_domains_are_the_same_address() {
        assert_eq!(pci_address("0000:65:00.0"), Some(P2000));
        assert_eq!(pci_address("00000000:65:00.0"), Some(P2000));
        assert_eq!(pci_address("00000000:C6:00.1"), Some((0, 0xc6, 0, 1)));
        for id in [
            "",
            "-i",
            "all",
            "0000:65:00.0 ; ls",
            "../0000:65:00.0",
            "0000:65:00",
            "65:00.0",
        ] {
            assert_eq!(pci_address(id), None, "{id:?}");
        }
    }

    #[test]
    fn macos_sysctl_memory_uses_two_thirds_of_valid_positive_bytes() {
        assert_eq!(parse_macos_memory("  12\n"), Some(8));
        assert_eq!(
            parse_macos_memory("18446744073709551615"),
            Some(12_297_829_382_473_034_410)
        );
        for invalid in ["", "\n", "garbage", "0", "18446744073709551616"] {
            assert_eq!(parse_macos_memory(invalid), None, "{invalid:?}");
        }
    }
}
