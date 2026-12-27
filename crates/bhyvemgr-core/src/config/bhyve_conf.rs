use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::str::FromStr;

use crate::config::app_conf::atomic_write;
use crate::model::device::*;

#[derive(Debug, Clone)]
pub struct BhyveConfig {
    pub name: String,
    pub globals: BTreeMap<String, String>,
    pub devices: Vec<BhyveDevice>,
    pub extra_raw: BTreeMap<String, String>,
    comments: Vec<String>,
    original_globals: BTreeMap<String, String>,
    original_devices: BTreeMap<PciSlot, OriginalDevice>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn network_attachments_round_trip_and_follow_pci_moves() {
        let raw = "# retain this comment\n# bhyvemgr-rs.net.0.10.0=bridge:bhyve0\n# bhyvemgr-rs.net.0.11.0=isolated\npci.0.10.0.device=virtio-net\npci.0.10.0.backend=tap10\npci.0.11.0.device=e1000\npci.0.11.0.backend=tap11\npci.0.12.0.device=virtio-net\npci.0.12.0.backend=netmap:em0\n";
        let mut cfg = BhyveConfig::parse(raw, "test");
        let modes: Vec<_> = cfg
            .devices
            .iter()
            .filter_map(|device| match device {
                BhyveDevice::Network(nic) => Some(nic.attachment.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(
            modes,
            [
                NetworkAttachment::Bridged("bhyve0".into()),
                NetworkAttachment::Isolated,
                NetworkAttachment::Auto,
            ]
        );
        cfg.move_device(0, PciSlot::new(0, 9, 0)).unwrap();
        let rendered = cfg.render();
        assert!(rendered.contains("# retain this comment\n"));
        assert!(rendered.contains("# bhyvemgr-rs.net.0.9.0=bridge:bhyve0\n"));
        assert!(rendered.contains("# bhyvemgr-rs.net.0.11.0=isolated\n"));
        assert!(!rendered.contains("# bhyvemgr-rs.net.0.10.0="));
        assert!(!rendered.contains("# bhyvemgr-rs.net.0.12.0="));
        let mut cfg = BhyveConfig::parse(&rendered, "test");
        cfg.remove_device(0);
        assert!(!cfg.render().contains("# bhyvemgr-rs.net.0.9.0="));
    }

    #[test]
    fn invalid_network_attachment_cannot_fall_back_to_auto() {
        let cfg = BhyveConfig::parse(
            "# bhyvemgr-rs.net.0.10.0=unknown\npci.0.10.0.device=virtio-net\npci.0.10.0.backend=tap10\n",
            "test",
        );
        let cfg = BhyveConfig::parse(&cfg.render(), "test");
        assert!(matches!(&cfg.devices[0], BhyveDevice::Network(nic)
            if matches!(&nic.attachment, NetworkAttachment::Bridged(bridge)
                if !crate::config::pf_rules::valid_interface(bridge))));
    }

    #[test]
    fn multicore_topology_renders_explicit_socket_count() {
        for cpus in [1, 2, 4, 8] {
            let cpus = cpus.to_string();
            let mut cfg = BhyveConfig::new_empty("test");
            cfg.set_global("cpus", &cpus);
            cfg.set_global("cores", &cpus);
            let rendered = cfg.render();
            let reparsed = BhyveConfig::parse(&rendered, "test");
            assert_eq!(reparsed.get_global("sockets"), "1");
            assert_eq!(reparsed.get_global("cpus"), cpus);
            if cpus != "1" {
                assert!(rendered.contains("sockets=1\n"));
            }
        }

        let mut cfg = BhyveConfig::parse("cpus=2\ncores=2\n", "test");
        assert!(cfg.render().contains("sockets=1\n"));
        cfg.set_global("cpus", "4");
        cfg.set_global("threads", "2");
        assert!(cfg.render().contains("sockets=1\n"));
        cfg.set_global("threads", "1");
        cfg.set_global("sockets", "2");
        assert!(cfg.render().contains("sockets=2\n"));
    }

    #[test]
    fn parses_native_implicit_and_explicit_topologies() {
        for (raw, cpus, sockets) in [
            ("cpus=8\n", 8, "8"),
            ("sockets=2\ncores=4\n", 8, "2"),
            ("cores=4\n", 4, "1"),
            ("cpus=8\nsockets=2\ncores=4\n", 8, "2"),
        ] {
            let cfg = BhyveConfig::parse(raw, "test");
            assert_eq!(cfg.cpu_topology(), Some((cpus, u64::from(cpus))));
            assert_eq!(cfg.get_global("sockets"), sockets);
            let cfg = BhyveConfig::parse(&cfg.render(), "test");
            assert_eq!(cfg.cpu_topology(), Some((cpus, u64::from(cpus))));
        }
    }

    #[test]
    fn legacy_repair_only_appends_missing_socket_count() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("bhyve_config.conf");
        let original = "# keep this comment\ncpus=4\ncores=4\ncustom=keep";
        fs::write(&path, original).unwrap();
        let cfg = BhyveConfig::load_from_file(&path, "test").unwrap();
        cfg.repair_legacy_socket_count(&path).unwrap();
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            format!("{original}\nsockets=1\n")
        );
        let repaired = fs::read_to_string(&path).unwrap();
        let cfg = BhyveConfig::load_from_file(&path, "test").unwrap();
        cfg.repair_legacy_socket_count(&path).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), repaired);
        for raw in ["cpus=4\n", "cpus=4\ncores=2\nsockets=2\n", "cores=4\n"] {
            fs::write(&path, raw).unwrap();
            let cfg = BhyveConfig::load_from_file(&path, "test").unwrap();
            cfg.repair_legacy_socket_count(&path).unwrap();
            assert_eq!(fs::read_to_string(&path).unwrap(), raw);
        }
    }

    #[test]
    fn unrelated_edits_preserve_existing_device_properties_and_paths() {
        let raw = "name=fedi\nacpi_tables=true\npci.0.3.0.device=nvme\npci.0.3.0.path=/vms/disk0.img\npci.0.3.0.custom=keep\npci.0.12.0.device=unknown\npci.0.12.0.custom=keep\n";
        let mut cfg = BhyveConfig::parse(raw, "fedi");
        cfg.set_global("memory.size", "2G");
        assert!(cfg.render().contains("acpi_tables=true\n"));
        cfg.move_device(0, PciSlot::new(0, 5, 0)).unwrap();
        let rendered = cfg.render();
        assert!(rendered.contains("pci.0.5.0.path=/vms/disk0.img\n"));
        assert!(rendered.contains("pci.0.5.0.custom=keep\n"));
        assert!(rendered.contains("pci.0.12.0.custom=keep\n"));
        assert!(!rendered.contains("pci.0.3.0."));
        cfg.remove_device(0);
        assert!(!cfg.render().contains("pci.0.5.0."));
    }

    #[test]
    fn moving_two_slots_together_preserves_each_devices_unknown_properties() {
        let mut cfg = BhyveConfig::parse(
            "name=test\npci.0.3.0.device=nvme\npci.0.3.0.custom=disk\npci.0.10.0.device=virtio-net\npci.0.10.0.custom=nic\n",
            "test",
        );
        let disk = PciSlot::new(0, 3, 0);
        let nic = PciSlot::new(0, 10, 0);
        assert!(cfg.move_devices(&[(0, nic)].into()).is_err());
        cfg.move_devices(&[(0, nic), (1, disk)].into()).unwrap();
        let rendered = cfg.render();
        assert!(rendered.contains("pci.0.3.0.custom=nic\n"));
        assert!(rendered.contains("pci.0.10.0.custom=disk\n"));
    }

    #[test]
    fn firmware_edit_removes_conflicting_legacy_and_per_device_values() {
        let mut cfg = BhyveConfig::parse(
            "bootrom=/top\nlpc.bootrom=/legacy\npci.0.31.0.device=lpc\npci.0.31.0.bootrom=/pci\npci.0.31.0.custom=keep\n",
            "test",
        );
        assert_eq!(cfg.firmware("bootrom", true), "/legacy");
        assert_eq!(cfg.firmware("bootrom", false), "/top");
        cfg.set_firmware("bootrom", "/updated".into(), false);
        let rendered = cfg.render();
        assert!(rendered.contains("bootrom=/updated\n"));
        assert!(rendered.contains("pci.0.31.0.custom=keep\n"));
        assert_eq!(rendered.matches("bootrom=").count(), 1);
        cfg.set_firmware("bootrom", String::new(), false);
        assert!(!cfg.render().contains("bootrom="));
    }
}

#[derive(Debug, Clone)]
struct OriginalDevice {
    props: BTreeMap<String, String>,
    generated: BTreeMap<String, String>,
}

impl BhyveConfig {
    pub fn default_globals() -> BTreeMap<String, String> {
        let mut m = BTreeMap::new();
        // System
        m.insert("bootrom".into(), String::new());
        m.insert("bootvars".into(), String::new());
        m.insert("destroy_on_poweroff".into(), "false".into());
        m.insert("rtc.use_localtime".into(), "true".into());
        m.insert("uuid".into(), String::new());
        m.insert("virtio_msix".into(), "true".into());
        m.insert("keyboard.layout".into(), String::new());
        // Processor
        m.insert("cpus".into(), "1".into());
        m.insert("cores".into(), "1".into());
        m.insert("threads".into(), "1".into());
        m.insert("sockets".into(), "1".into());
        // Memory
        m.insert("memory.guest_in_core".into(), "false".into());
        m.insert("memory.size".into(), "256M".into());
        m.insert("memory.wired".into(), "false".into());
        // ACPI
        m.insert("acpi_tables".into(), "true".into());
        m.insert("acpi_tables_in_memory".into(), "true".into());
        // Debugging
        m.insert("gdb.address".into(), "localhost".into());
        m.insert("gdb.port".into(), "0".into());
        m.insert("gdb.wait".into(), "false".into());
        // TPM
        m.insert("tpm.path".into(), String::new());
        m.insert("tpm.type".into(), String::new());
        m.insert("tpm.version".into(), String::new());
        // x86
        m.insert("x86.mptable".into(), "true".into());
        m.insert("x86.x2apic".into(), "false".into());
        m.insert("x86.strictio".into(), "false".into());
        m.insert("x86.strictmsr".into(), "true".into());
        m.insert("x86.verbosemsr".into(), "false".into());
        m.insert("x86.vmexit_on_hlt".into(), "false".into());
        m.insert("x86.vmexit_on_pause".into(), "false".into());
        // BIOS / SMBIOS
        m.insert("bios.vendor".into(), "BHYVE".into());
        m.insert("bios.version".into(), "14.0".into());
        m.insert("bios.release_date".into(), "10/17/2021".into());
        m.insert("system.family_name".into(), "Virtual Machine".into());
        m.insert("system.manufacturer".into(), "FreeBSD".into());
        m.insert("system.product_name".into(), "BHYVE".into());
        m.insert("system.serial_number".into(), "None".into());
        m.insert("system.sku".into(), "None".into());
        m.insert("system.version".into(), "1.0".into());
        m.insert("board.manufacturer".into(), "FreeBSD".into());
        m.insert("board.product_name".into(), "BHYVE".into());
        m.insert("board.version".into(), "1.0".into());
        m.insert("board.serial_number".into(), "None".into());
        m.insert("board.asset_tag".into(), "None".into());
        m.insert("board.location".into(), "None".into());
        m.insert("chassis.manufacturer".into(), "FreeBSD".into());
        m.insert("chassis.version".into(), "1.0".into());
        m.insert("chassis.serial_number".into(), "None".into());
        m.insert("chassis.asset_tag".into(), "None".into());
        m.insert("chassis.sku".into(), "None".into());
        m
    }

    pub fn new_empty(vm_id: &str) -> Self {
        Self {
            name: vm_id.to_string(),
            globals: Self::default_globals(),
            devices: vec![BhyveDevice::Hostbridge {
                pci: PciSlot::new(0, 0, 0),
                kind: HostbridgeKind::Hostbridge,
            }],
            extra_raw: BTreeMap::new(),
            comments: Vec::new(),
            original_globals: BTreeMap::new(),
            original_devices: BTreeMap::new(),
        }
    }

    pub fn get_global(&self, key: &str) -> String {
        self.globals.get(key).cloned().unwrap_or_default()
    }

    pub fn set_global(&mut self, key: &str, value: impl Into<String>) {
        self.globals.insert(key.to_string(), value.into());
    }

    pub fn load_from_file(path: &Path, vm_id: &str) -> Result<Self, std::io::Error> {
        let content = fs::read_to_string(path)?;
        Ok(Self::parse(&content, vm_id))
    }

    pub fn parse(content: &str, vm_id: &str) -> Self {
        let mut globals = Self::default_globals();
        let mut original_globals = BTreeMap::new();
        let mut name = vm_id.to_string();
        let mut pci_groups: BTreeMap<PciSlot, BTreeMap<String, String>> = BTreeMap::new();
        let mut extra_raw = BTreeMap::new();
        let mut comments = Vec::new();
        let mut attachments = BTreeMap::new();

        for raw_line in content.lines() {
            let line = raw_line.trim();
            if line.is_empty() {
                continue;
            }
            if let Some((slot, mode)) = line
                .strip_prefix("# bhyvemgr-rs.net.")
                .map(|rest| rest.split_once('=').unwrap_or((rest, "")))
                .and_then(|(slot, mode)| PciSlot::from_str(slot).ok().map(|slot| (slot, mode)))
            {
                let attachment = if mode == "isolated" {
                    NetworkAttachment::Isolated
                } else if let Some(bridge) = mode.strip_prefix("bridge:") {
                    NetworkAttachment::Bridged(bridge.to_owned())
                } else {
                    // Keep malformed settings fail-closed, even after another edit.
                    NetworkAttachment::Bridged(format!("invalid:{mode}"))
                };
                attachments
                    .entry(slot)
                    .and_modify(|previous| {
                        if *previous != attachment {
                            *previous = NetworkAttachment::Bridged("invalid:duplicate".into());
                        }
                    })
                    .or_insert(attachment);
                continue;
            }
            if line.starts_with('#') {
                comments.push(raw_line.to_owned());
                continue;
            }
            let Some((k, v)) = line.split_once('=') else {
                comments.push(raw_line.to_owned());
                continue;
            };
            let key = k.trim();
            let val = v.trim();
            if key == "name" {
                name = val.to_string();
            } else if let Some(rest) = key.strip_prefix("pci.") {
                let parts: Vec<&str> = rest.splitn(4, '.').collect();
                if parts.len() == 4 {
                    if let Ok(slot) =
                        PciSlot::from_str(&format!("{}.{}.{}", parts[0], parts[1], parts[2]))
                    {
                        pci_groups
                            .entry(slot)
                            .or_default()
                            .insert(parts[3].to_string(), val.to_string());
                        continue;
                    }
                }
                extra_raw.insert(key.to_string(), val.to_string());
            } else if globals.contains_key(key) {
                globals.insert(key.to_string(), val.to_string());
                original_globals.insert(key.to_string(), val.to_string());
            } else {
                extra_raw.insert(key.to_string(), val.to_string());
            }
        }

        // Match bhyve's implicit defaults, including CPU-only configurations.
        // Older wizard versions omitted sockets=1 for explicit multicore layouts.
        if let Some(cpus) = globals["cpus"].parse::<u32>().ok().filter(|&n| n > 0) {
            if !original_globals.contains_key("sockets") {
                let single_socket = globals["cores"]
                    .parse::<u32>()
                    .ok()
                    .and_then(|cores| cores.checked_mul(globals["threads"].parse().ok()?))
                    == Some(cpus);
                if !single_socket {
                    globals.insert("sockets".into(), cpus.to_string());
                }
            }
        }
        if !original_globals.contains_key("cpus") {
            let count = ["sockets", "cores", "threads"]
                .iter()
                .try_fold(1_u32, |count, key| {
                    count.checked_mul(globals[*key].parse().ok()?)
                });
            if let Some(count) = count {
                globals.insert("cpus".into(), count.to_string());
            }
        }

        let mut devices = Vec::new();
        let mut original_devices = BTreeMap::new();
        for (slot, props) in pci_groups {
            let prev_len = devices.len();
            let dev_type = props.get("device").map(|s| s.as_str()).unwrap_or("");
            let ahci = matches!(dev_type, "ahci" | "ahci-hd" | "ahci-cd");
            let get = |k: &str| {
                let port_key = format!("port.0.{k}");
                (if ahci {
                    props.get(&port_key).or_else(|| props.get(k))
                } else {
                    props.get(k)
                })
                .cloned()
                .unwrap_or_default()
            };
            let flag = |k: &str| crate::config::app_conf::parse_bool(&get(k));
            match dev_type {
                "hostbridge" => devices.push(BhyveDevice::Hostbridge {
                    pci: slot,
                    kind: HostbridgeKind::Hostbridge,
                }),
                "amdhostbridge" => devices.push(BhyveDevice::Hostbridge {
                    pci: slot,
                    kind: HostbridgeKind::AmdHostbridge,
                }),
                "virtio-rnd" => devices.push(BhyveDevice::Rng { pci: slot }),
                "nvme" | "virtio-blk" | "ahci" | "ahci-hd" | "ahci-cd" | "virtio-scsi"
                | "virtual-scsi"
                    if !ahci
                        || !props
                            .keys()
                            .any(|key| key.starts_with("port.") && !key.starts_with("port.0.")) =>
                {
                    let controller = match dev_type {
                        "nvme" => StorageController::Nvme,
                        "virtio-blk" => StorageController::VirtioBlk,
                        "ahci-hd" => StorageController::AhciHd,
                        "ahci-cd" => StorageController::AhciCd,
                        "ahci" if get("type") == "cd" => StorageController::AhciCd,
                        "ahci" => StorageController::AhciHd,
                        _ => StorageController::VirtualScsi,
                    };
                    let path = if !get("path").is_empty() {
                        get("path")
                    } else if !get("devpath").is_empty() {
                        get("devpath")
                    } else if !get("dev").is_empty() {
                        get("dev")
                    } else {
                        String::new()
                    };
                    let backend_type = if path.starts_with("/dev/zvol/") {
                        StorageBackendType::ZfsSparseVolume
                    } else {
                        StorageBackendType::ImageFile
                    };
                    devices.push(BhyveDevice::Storage(StorageDevice {
                        pci: slot,
                        controller,
                        backend_type,
                        path,
                        size_gb: get("storage_size").parse().unwrap_or(0),
                        nocache: flag("nocache"),
                        nodelete: flag("nodelete"),
                        sync: flag("sync"),
                        direct: flag("direct"),
                        ro: flag("ro"),
                        ser: get("ser"),
                        sectorsize: if get("sectorsize").is_empty() {
                            "512".into()
                        } else {
                            get("sectorsize")
                        },
                        nmrr: get("nmrr").parse().unwrap_or(0),
                        rev: get("rev"),
                        model: get("model"),
                        maxq: get("maxq").parse().unwrap_or(16),
                        qsz: get("qsz").parse().unwrap_or(2048),
                        ioslots: get("ioslots").parse().unwrap_or(8),
                        sectsz: get("sectsz").parse().unwrap_or(512),
                        eui64: get("eui64").parse().unwrap_or(0),
                        dsm: if get("dsm").is_empty() {
                            "auto".into()
                        } else {
                            get("dsm")
                        },
                        ram_mb: get("ram").parse().unwrap_or(0),
                        port: get("port").parse().unwrap_or(0),
                        iid: get("iid").parse().unwrap_or(0),
                    }));
                }
                "virtio-net" | "e1000" => {
                    let model = if dev_type == "e1000" {
                        NetworkModel::E1000
                    } else {
                        NetworkModel::VirtioNet
                    };
                    devices.push(BhyveDevice::Network(NetworkDevice {
                        pci: slot,
                        model,
                        backend: get("backend"),
                        attachment: attachments.remove(&slot).unwrap_or_default(),
                        mac: get("mac"),
                        mtu: get("mtu").parse().unwrap_or(1500),
                    }));
                }
                "fbuf" => devices.push(BhyveDevice::Display(DisplayDevice {
                    pci: slot,
                    tcp: props
                        .get("rfb")
                        .or_else(|| props.get("tcp"))
                        .cloned()
                        .unwrap_or_default(),
                    width: get("w").parse().unwrap_or(1280),
                    height: get("h").parse().unwrap_or(720),
                    vga: if get("vga").is_empty() {
                        "off".into()
                    } else {
                        get("vga")
                    },
                    wait_vnc: flag("wait"),
                    password: get("password"),
                })),
                "virtio-console" => devices.push(BhyveDevice::Console(ConsoleDevice {
                    pci: slot,
                    name: get("port.0.name"),
                    path: get("port.0.path"),
                    port: 0,
                })),
                "lpc" => devices.push(BhyveDevice::Lpc(LpcDevice {
                    pci: slot,
                    bootrom: get("bootrom"),
                    bootvars: get("bootvars"),
                    com1: get("com1.path"),
                    com2: get("com2.path"),
                    com3: get("com3.path"),
                    com4: get("com4.path"),
                    fwcfg: get("fwcfg"),
                    pctestdev: flag("pc-testdev"),
                })),
                "virtio-9p" => devices.push(BhyveDevice::ShareFolder(ShareDevice {
                    pci: slot,
                    sharename: get("sharename"),
                    path: get("path"),
                    ro: flag("ro"),
                })),
                "passthru" => devices.push(BhyveDevice::Passthru(PassthruDevice {
                    pci: slot,
                    bus: get("bus").parse().unwrap_or(0),
                    slot: get("slot").parse().unwrap_or(0),
                    func: get("func").parse().unwrap_or(0),
                    pptdev: get("pptdev"),
                    rom: get("rom"),
                })),
                "hda" => devices.push(BhyveDevice::Audio(AudioDevice {
                    pci: slot,
                    play: get("play"),
                    rec: get("rec"),
                })),
                "virtio-input" => devices.push(BhyveDevice::Input(InputDevice {
                    pci: slot,
                    path: get("path"),
                })),
                "xhci" => devices.push(BhyveDevice::UsbXhci(UsbDevice {
                    pci: slot,
                    slot: 1,
                    slot_device: if get("slot.1.device").is_empty() {
                        "tablet".into()
                    } else {
                        get("slot.1.device")
                    },
                })),
                _ => {
                    for (k, v) in &props {
                        extra_raw.insert(format!("{}.{k}", slot.config_prefix()), v.clone());
                    }
                }
            }
            if devices.len() != prev_len {
                let generated = Self::device_props(&devices[prev_len]);
                original_devices.insert(slot, OriginalDevice { props, generated });
            }
        }

        Self {
            name,
            globals,
            devices,
            extra_raw,
            comments,
            original_globals,
            original_devices,
        }
    }

    pub fn move_device(&mut self, index: usize, slot: PciSlot) -> Result<(), String> {
        if index >= self.devices.len() {
            return Ok(());
        }
        self.move_devices(&[(index, slot)].into())
    }

    /// Validate the final layout before moving any device or preserved property.
    pub fn move_devices(&mut self, moves: &BTreeMap<usize, PciSlot>) -> Result<(), String> {
        if moves.is_empty() {
            return Ok(());
        }
        let mut occupied = std::collections::BTreeSet::new();
        for (index, device) in self.devices.iter().enumerate() {
            let slot = *moves.get(&index).unwrap_or(device.pci());
            if !occupied.insert(slot)
                || (slot != *device.pci()
                    && self
                        .extra_raw
                        .keys()
                        .any(|key| key.starts_with(&format!("{}.", slot.config_prefix()))))
            {
                return Err(format!("PCI 槽位 {slot} 已占用"));
            }
        }
        let originals: Vec<_> = moves
            .iter()
            .filter_map(|(&index, &slot)| {
                let Some(device) = self.devices.get_mut(index) else {
                    return None;
                };
                let old = *device.pci();
                device.set_pci(slot);
                self.original_devices
                    .remove(&old)
                    .map(|props| (slot, props))
            })
            .collect();
        self.original_devices.extend(originals);
        Ok(())
    }

    pub fn firmware(&self, key: &str, legacy: bool) -> String {
        let top = self.get_global(key);
        let lpc = self
            .extra_raw
            .get(&format!("lpc.{key}"))
            .cloned()
            .unwrap_or_default();
        let values = if legacy { [lpc, top] } else { [top, lpc] };
        values
            .into_iter()
            .find(|value| !value.is_empty())
            .unwrap_or_else(|| {
                self.devices
                    .iter()
                    .find_map(|device| match device {
                        BhyveDevice::Lpc(lpc) if key == "bootrom" => Some(lpc.bootrom.clone()),
                        BhyveDevice::Lpc(lpc) if key == "bootvars" => Some(lpc.bootvars.clone()),
                        _ => None,
                    })
                    .unwrap_or_default()
            })
    }

    pub fn set_firmware(&mut self, key: &str, value: String, legacy: bool) {
        let lpc_key = format!("lpc.{key}");
        self.globals.remove(key);
        self.extra_raw.remove(&lpc_key);
        for device in &mut self.devices {
            if let BhyveDevice::Lpc(lpc) = device {
                match key {
                    "bootrom" => lpc.bootrom.clear(),
                    "bootvars" => lpc.bootvars.clear(),
                    _ => {}
                }
            }
        }
        if !value.is_empty() {
            if legacy {
                self.extra_raw.insert(lpc_key, value);
            } else {
                self.set_global(key, value);
            }
        }
    }

    pub fn remove_device(&mut self, index: usize) {
        let device = self.devices.remove(index);
        self.original_devices.remove(device.pci());
    }

    pub fn slot_in_use(&self, slot: &PciSlot) -> bool {
        self.devices.iter().any(|d| d.pci() == slot)
            || self
                .extra_raw
                .keys()
                .any(|key| key.starts_with(&format!("{}.", slot.config_prefix())))
    }

    /// Repair only the omitted socket count produced by older wizard versions.
    pub(crate) fn repair_legacy_socket_count(&self, path: &Path) -> std::io::Result<()> {
        let mut raw = fs::read_to_string(path)?;
        let current = Self::parse(&raw, &self.name);
        if current.name == self.name
            && !current.original_globals.contains_key("sockets")
            && current.original_globals.contains_key("cpus")
            && current.get_global("sockets") == "1"
            && current
                .cpu_topology()
                .is_some_and(|(cpus, product)| cpus > 1 && u64::from(cpus) == product)
        {
            if !raw.ends_with('\n') {
                raw.push('\n');
            }
            raw.push_str("sockets=1\n");
            atomic_write(path, &raw)?;
        }
        Ok(())
    }

    pub fn cpu_topology(&self) -> Option<(u32, u64)> {
        let [cpus, sockets, cores, threads] = ["cpus", "sockets", "cores", "threads"]
            .map(|key| self.get_global(key).parse::<u32>().ok().filter(|&n| n > 0));
        let product = u64::from(sockets?)
            .checked_mul(u64::from(cores?))?
            .checked_mul(u64::from(threads?))?;
        Some((cpus?, product))
    }

    pub fn render(&self) -> String {
        let defaults = Self::default_globals();
        let mut lines = Vec::new();
        lines.push(format!("name={}", self.name));

        // bhyve defaults sockets to cpus, rather than to one. When a topology
        // is configured explicitly, write its socket count even if it is one.
        let explicit_topology = self
            .cpu_topology()
            .is_some_and(|(cpus, product)| cpus > 1 && u64::from(cpus) == product);

        for (k, v) in &self.globals {
            let def = defaults.get(k).map(|s| s.as_str()).unwrap_or("");
            let required_socket_count = explicit_topology && k == "sockets";
            if !v.is_empty()
                && (v != def || self.original_globals.contains_key(k) || required_socket_count)
            {
                lines.push(format!("{k}={v}"));
            }
        }

        for d in &self.devices {
            if let BhyveDevice::Network(nic) = d {
                let mode = match &nic.attachment {
                    NetworkAttachment::Auto => None,
                    NetworkAttachment::Isolated => Some("isolated".to_owned()),
                    NetworkAttachment::Bridged(bridge) => Some(format!("bridge:{bridge}")),
                };
                if let Some(mode) = mode {
                    lines.push(format!("# bhyvemgr-rs.net.{}={mode}", nic.pci));
                }
            }
            let p = d.pci().config_prefix();
            let mut props = Self::device_props(d);
            if let Some(original) = self.original_devices.get(&d.pci()) {
                let mut merged = original.props.clone();
                for (key, previous) in &original.generated {
                    if props.get(key) != Some(previous) {
                        merged.remove(key);
                        if matches!(key.as_str(), "path" | "devpath" | "dev" | "port.0.path") {
                            merged.remove("path");
                            merged.remove("devpath");
                            merged.remove("dev");
                            merged.remove("port.0.path");
                        }
                        if key == "tcp" {
                            merged.remove("rfb");
                        }
                    }
                }
                if original
                    .props
                    .get("device")
                    .is_some_and(|value| matches!(value.as_str(), "ahci-hd" | "ahci-cd"))
                    && props != original.generated
                {
                    merged.insert("device".into(), props["device"].clone());
                    if let Some(kind) = props.get("port.0.type") {
                        merged.insert("port.0.type".into(), kind.clone());
                    }
                    for (key, value) in &props {
                        if let Some(old_key) = key.strip_prefix("port.0.") {
                            merged.remove(old_key);
                            merged.insert(key.clone(), value.clone());
                        }
                    }
                }
                for (key, value) in props {
                    if original.generated.get(&key) != Some(&value) {
                        merged.insert(key, value);
                    }
                }
                props = merged;
            }
            lines.extend(
                props
                    .into_iter()
                    .map(|(key, value)| format!("{p}.{key}={value}")),
            );
        }

        for (k, v) in &self.extra_raw {
            lines.push(format!("{k}={v}"));
        }

        lines.sort_unstable_by(|a, b| {
            a.split_once('=')
                .map(|kv| kv.0)
                .cmp(&b.split_once('=').map(|kv| kv.0))
        });
        self.comments
            .iter()
            .map(String::as_str)
            .chain(lines.iter().map(String::as_str))
            .collect::<Vec<_>>()
            .join("\n")
            + "\n"
    }

    fn device_props(d: &BhyveDevice) -> BTreeMap<String, String> {
        let mut lines = Vec::new();
        let p = "";
        let name = match d {
            BhyveDevice::Storage(s)
                if matches!(
                    s.controller,
                    StorageController::AhciHd | StorageController::AhciCd
                ) =>
            {
                "ahci"
            }
            BhyveDevice::Storage(s) if s.controller == StorageController::VirtualScsi => {
                "virtio-scsi"
            }
            _ => d.device_name(),
        };
        lines.push(format!("{p}.device={name}"));
        match d {
            BhyveDevice::Hostbridge { .. } | BhyveDevice::Rng { .. } => {}
            BhyveDevice::Storage(s) => {
                let port_prefix = if name == "ahci" {
                    let ty = if s.controller == StorageController::AhciHd {
                        "hd"
                    } else {
                        "cd"
                    };
                    lines.push(format!("{p}.port.0.type={ty}"));
                    "port.0."
                } else {
                    ""
                };
                if !s.path.is_empty() {
                    let key = if s.controller == StorageController::VirtualScsi {
                        "dev"
                    } else {
                        "path"
                    };
                    lines.push(format!("{p}.{port_prefix}{key}={}", s.path));
                }
                if s.nocache {
                    lines.push(format!("{p}.{port_prefix}nocache=true"));
                }
                if s.nodelete {
                    lines.push(format!("{p}.{port_prefix}nodelete=true"));
                }
                if s.sync {
                    lines.push(format!("{p}.{port_prefix}sync=true"));
                }
                if s.direct {
                    lines.push(format!("{p}.{port_prefix}direct=true"));
                }
                if s.ro {
                    lines.push(format!("{p}.{port_prefix}ro=true"));
                }
                if !s.ser.is_empty() {
                    lines.push(format!("{p}.{port_prefix}ser={}", s.ser));
                }
                if s.controller == StorageController::Nvme {
                    lines.push(format!("{p}.maxq={}", s.maxq));
                    lines.push(format!("{p}.qsz={}", s.qsz));
                    lines.push(format!("{p}.ioslots={}", s.ioslots));
                    lines.push(format!("{p}.sectsz={}", s.sectsz));
                    if s.eui64 > 0 {
                        lines.push(format!("{p}.eui64={}", s.eui64));
                    }
                    if !s.dsm.is_empty() {
                        lines.push(format!("{p}.dsm={}", s.dsm));
                    }
                    if s.ram_mb > 0 {
                        lines.push(format!("{p}.ram={}", s.ram_mb));
                    }
                } else if s.controller == StorageController::AhciHd {
                    if !s.sectorsize.is_empty() {
                        lines.push(format!("{p}.{port_prefix}sectorsize={}", s.sectorsize));
                    }
                    if s.nmrr > 0 {
                        lines.push(format!("{p}.{port_prefix}nmrr={}", s.nmrr));
                    }
                    if !s.rev.is_empty() {
                        lines.push(format!("{p}.{port_prefix}rev={}", s.rev));
                    }
                    if !s.model.is_empty() {
                        lines.push(format!("{p}.{port_prefix}model={}", s.model));
                    }
                }
            }
            BhyveDevice::Network(n) => {
                if !n.backend.is_empty() {
                    lines.push(format!("{p}.backend={}", n.backend));
                }
                if !n.mac.is_empty() {
                    lines.push(format!("{p}.mac={}", n.mac));
                }
                if n.mtu > 0 {
                    lines.push(format!("{p}.mtu={}", n.mtu));
                }
            }
            BhyveDevice::Display(disp) => {
                if !disp.tcp.is_empty() {
                    lines.push(format!("{p}.tcp={}", disp.tcp));
                }
                lines.push(format!("{p}.w={}", disp.width));
                lines.push(format!("{p}.h={}", disp.height));
                if !disp.vga.is_empty() {
                    lines.push(format!("{p}.vga={}", disp.vga));
                }
                if disp.wait_vnc {
                    lines.push(format!("{p}.wait=true"));
                }
                if !disp.password.is_empty() {
                    lines.push(format!("{p}.password={}", disp.password));
                }
            }
            BhyveDevice::Console(c) => {
                lines.push(format!("{p}.port.{}.name={}", c.port, c.name));
                lines.push(format!("{p}.port.{}.path={}", c.port, c.path));
            }
            BhyveDevice::Lpc(l) => {
                if !l.bootrom.is_empty() {
                    lines.push(format!("{p}.bootrom={}", l.bootrom));
                }
                if !l.bootvars.is_empty() {
                    lines.push(format!("{p}.bootvars={}", l.bootvars));
                }
                if !l.com1.is_empty() {
                    lines.push(format!("{p}.com1.path={}", l.com1));
                }
                if !l.com2.is_empty() {
                    lines.push(format!("{p}.com2.path={}", l.com2));
                }
                if !l.com3.is_empty() {
                    lines.push(format!("{p}.com3.path={}", l.com3));
                }
                if !l.com4.is_empty() {
                    lines.push(format!("{p}.com4.path={}", l.com4));
                }
                if !l.fwcfg.is_empty() {
                    lines.push(format!("{p}.fwcfg={}", l.fwcfg));
                }
                if l.pctestdev {
                    lines.push(format!("{p}.pc-testdev=true"));
                }
            }
            BhyveDevice::ShareFolder(s) => {
                lines.push(format!("{p}.sharename={}", s.sharename));
                lines.push(format!("{p}.path={}", s.path));
                if s.ro {
                    lines.push(format!("{p}.ro=true"));
                }
            }
            BhyveDevice::Passthru(pt) => {
                if !pt.pptdev.is_empty() {
                    lines.push(format!("{p}.pptdev={}", pt.pptdev));
                } else {
                    lines.push(format!("{p}.bus={}", pt.bus));
                    lines.push(format!("{p}.slot={}", pt.slot));
                    lines.push(format!("{p}.func={}", pt.func));
                }
                if !pt.rom.is_empty() {
                    lines.push(format!("{p}.rom={}", pt.rom));
                }
            }
            BhyveDevice::Audio(a) => {
                if !a.play.is_empty() {
                    lines.push(format!("{p}.play={}", a.play));
                }
                if !a.rec.is_empty() {
                    lines.push(format!("{p}.rec={}", a.rec));
                }
            }
            BhyveDevice::Input(i) => {
                if !i.path.is_empty() {
                    lines.push(format!("{p}.path={}", i.path));
                }
            }
            BhyveDevice::UsbXhci(u) => {
                lines.push(format!("{p}.slot.{}.device={}", u.slot, u.slot_device));
            }
        }
        lines
            .into_iter()
            .filter_map(|line| {
                let (key, value) = line[1..].split_once('=')?;
                Some((key.to_owned(), value.to_owned()))
            })
            .collect()
    }

    pub fn save_to_file(&self, path: &Path) -> Result<(), std::io::Error> {
        atomic_write(path, &self.render())
    }
}
