use std::fmt;
use std::str::FromStr;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PciSlot {
    pub bus: u8,
    pub slot: u8,
    pub func: u8,
}

impl PciSlot {
    pub fn new(bus: u8, slot: u8, func: u8) -> Self {
        Self { bus, slot, func }
    }

    pub fn config_prefix(&self) -> String {
        format!("pci.{}.{}.{}", self.bus, self.slot, self.func)
    }
}

impl fmt::Display for PciSlot {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}.{}", self.bus, self.slot, self.func)
    }
}

impl FromStr for PciSlot {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let parts: Vec<&str> = s.trim().split('.').collect();
        if parts.len() != 3 {
            return Err(format!("invalid pci slot: {s}"));
        }
        let bus = parts[0].parse::<u8>().map_err(|e| e.to_string())?;
        let slot = parts[1].parse::<u8>().map_err(|e| e.to_string())?;
        let func = parts[2].parse::<u8>().map_err(|e| e.to_string())?;
        if slot > 31 || func > 7 {
            return Err(format!("invalid pci slot: {s}"));
        }
        Ok(Self { bus, slot, func })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeviceKind {
    Hostbridge,
    Storage,
    Network,
    Display,
    Console,
    Lpc,
    ShareFolder,
    Passthru,
    Audio,
    Input,
    UsbXhci,
    Rng,
}

impl DeviceKind {
    pub fn label_zh(self) -> &'static str {
        match self {
            Self::Hostbridge => "主桥 (Hostbridge)",
            Self::Storage => "存储控制器 / 磁盘",
            Self::Network => "网络适配器",
            Self::Display => "显卡与 VNC (fbuf)",
            Self::Console => "VirtIO 控制台",
            Self::Lpc => "LPC / BootROM / 串口",
            Self::ShareFolder => "9P 共享文件夹",
            Self::Passthru => "PCI 物理直通",
            Self::Audio => "HDA 音频设备",
            Self::Input => "VirtIO 输入设备",
            Self::UsbXhci => "USB xHCI 控制器",
            Self::Rng => "硬件随机数 (RNG)",
        }
    }

    pub const ALL: &'static [DeviceKind] = &[
        DeviceKind::Storage,
        DeviceKind::Network,
        DeviceKind::Display,
        DeviceKind::Console,
        DeviceKind::Lpc,
        DeviceKind::ShareFolder,
        DeviceKind::Passthru,
        DeviceKind::Audio,
        DeviceKind::Input,
        DeviceKind::UsbXhci,
        DeviceKind::Hostbridge,
        DeviceKind::Rng,
    ];
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostbridgeKind {
    Hostbridge,
    AmdHostbridge,
}

impl HostbridgeKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Hostbridge => "hostbridge",
            Self::AmdHostbridge => "amdhostbridge",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StorageController {
    AhciCd,
    AhciHd,
    Nvme,
    VirtioBlk,
    VirtualScsi,
}

impl StorageController {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::AhciCd => "ahci-cd",
            Self::AhciHd => "ahci-hd",
            Self::Nvme => "nvme",
            Self::VirtioBlk => "virtio-blk",
            Self::VirtualScsi => "virtual-scsi",
        }
    }

    pub const ALL: &'static [StorageController] = &[
        StorageController::Nvme,
        StorageController::VirtioBlk,
        StorageController::AhciHd,
        StorageController::AhciCd,
        StorageController::VirtualScsi,
    ];
}

impl fmt::Display for StorageController {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StorageBackendType {
    ImageFile,
    ZfsSparseVolume,
    ZfsVolume,
}

impl StorageBackendType {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ImageFile => "image file",
            Self::ZfsSparseVolume => "zfs sparse volume",
            Self::ZfsVolume => "zfs volume",
        }
    }
}

impl fmt::Display for StorageBackendType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::ImageFile => "Raw 镜像文件",
            Self::ZfsSparseVolume => "ZFS 稀疏卷",
            Self::ZfsVolume => "ZFS 卷",
        })
    }
}

#[derive(Debug, Clone)]
pub struct StorageDevice {
    pub pci: PciSlot,
    pub controller: StorageController,
    pub backend_type: StorageBackendType,
    pub path: String,
    pub size_gb: u64,
    pub nocache: bool,
    pub nodelete: bool,
    pub sync: bool,
    pub direct: bool,
    pub ro: bool,
    pub ser: String,
    // AHCI options
    pub sectorsize: String,
    pub nmrr: u32,
    pub rev: String,
    pub model: String,
    // NVMe options
    pub maxq: u32,
    pub qsz: u32,
    pub ioslots: u32,
    pub sectsz: u32,
    pub eui64: u64,
    pub dsm: String,
    pub ram_mb: u32,
    // AHCI multi-port / SCSI
    pub port: u8,
    pub iid: u8,
}

impl Default for StorageDevice {
    fn default() -> Self {
        Self {
            pci: PciSlot::new(0, 3, 0),
            controller: StorageController::Nvme,
            backend_type: StorageBackendType::ImageFile,
            path: String::new(),
            size_gb: 20,
            nocache: false,
            nodelete: false,
            sync: false,
            direct: false,
            ro: false,
            ser: String::new(),
            sectorsize: "512".into(),
            nmrr: 0,
            rev: String::new(),
            model: String::new(),
            maxq: 16,
            qsz: 2048,
            ioslots: 8,
            sectsz: 512,
            eui64: 0,
            dsm: "auto".into(),
            ram_mb: 0,
            port: 0,
            iid: 0,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NetworkModel {
    VirtioNet,
    E1000,
}

impl NetworkModel {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::VirtioNet => "virtio-net",
            Self::E1000 => "e1000",
        }
    }

    pub const ALL: &'static [NetworkModel] = &[NetworkModel::VirtioNet, NetworkModel::E1000];
}

impl fmt::Display for NetworkModel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum NetworkAttachment {
    #[default]
    Auto,
    Bridged(String),
    Isolated,
}

#[derive(Debug, Clone)]
pub struct NetworkDevice {
    pub pci: PciSlot,
    pub model: NetworkModel,
    pub backend: String,
    pub attachment: NetworkAttachment,
    pub mac: String,
    pub mtu: u16,
}

#[derive(Debug, Clone)]
pub struct DisplayDevice {
    pub pci: PciSlot,
    pub tcp: String,
    pub width: u32,
    pub height: u32,
    pub vga: String,
    pub wait_vnc: bool,
    pub password: String,
}

#[derive(Debug, Clone)]
pub struct ConsoleDevice {
    pub pci: PciSlot,
    pub name: String,
    pub path: String,
    pub port: u8,
}

#[derive(Debug, Clone)]
pub struct LpcDevice {
    pub pci: PciSlot,
    pub bootrom: String,
    pub bootvars: String,
    pub com1: String,
    pub com2: String,
    pub com3: String,
    pub com4: String,
    pub fwcfg: String,
    pub pctestdev: bool,
}

#[derive(Debug, Clone)]
pub struct ShareDevice {
    pub pci: PciSlot,
    pub sharename: String,
    pub path: String,
    pub ro: bool,
}

#[derive(Debug, Clone)]
pub struct PassthruDevice {
    pub pci: PciSlot,
    pub bus: u8,
    pub slot: u8,
    pub func: u8,
    pub pptdev: String,
    pub rom: String,
}

#[derive(Debug, Clone)]
pub struct AudioDevice {
    pub pci: PciSlot,
    pub play: String,
    pub rec: String,
}

#[derive(Debug, Clone)]
pub struct InputDevice {
    pub pci: PciSlot,
    pub path: String,
}

#[derive(Debug, Clone)]
pub struct UsbDevice {
    pub pci: PciSlot,
    pub slot: u8,
    pub slot_device: String,
}

#[derive(Debug, Clone)]
pub enum BhyveDevice {
    Hostbridge { pci: PciSlot, kind: HostbridgeKind },
    Storage(StorageDevice),
    Network(NetworkDevice),
    Display(DisplayDevice),
    Console(ConsoleDevice),
    Lpc(LpcDevice),
    ShareFolder(ShareDevice),
    Passthru(PassthruDevice),
    Audio(AudioDevice),
    Input(InputDevice),
    UsbXhci(UsbDevice),
    Rng { pci: PciSlot },
}

impl BhyveDevice {
    pub fn kind(&self) -> DeviceKind {
        match self {
            Self::Hostbridge { .. } => DeviceKind::Hostbridge,
            Self::Storage(_) => DeviceKind::Storage,
            Self::Network(_) => DeviceKind::Network,
            Self::Display(_) => DeviceKind::Display,
            Self::Console(_) => DeviceKind::Console,
            Self::Lpc(_) => DeviceKind::Lpc,
            Self::ShareFolder(_) => DeviceKind::ShareFolder,
            Self::Passthru(_) => DeviceKind::Passthru,
            Self::Audio(_) => DeviceKind::Audio,
            Self::Input(_) => DeviceKind::Input,
            Self::UsbXhci(_) => DeviceKind::UsbXhci,
            Self::Rng { .. } => DeviceKind::Rng,
        }
    }

    pub fn pci(&self) -> &PciSlot {
        match self {
            Self::Hostbridge { pci, .. } | Self::Rng { pci } => pci,
            Self::Storage(d) => &d.pci,
            Self::Network(d) => &d.pci,
            Self::Display(d) => &d.pci,
            Self::Console(d) => &d.pci,
            Self::Lpc(d) => &d.pci,
            Self::ShareFolder(d) => &d.pci,
            Self::Passthru(d) => &d.pci,
            Self::Audio(d) => &d.pci,
            Self::Input(d) => &d.pci,
            Self::UsbXhci(d) => &d.pci,
        }
    }

    pub fn set_pci(&mut self, slot: PciSlot) {
        match self {
            Self::Hostbridge { pci, .. } | Self::Rng { pci } => *pci = slot,
            Self::Storage(d) => d.pci = slot,
            Self::Network(d) => d.pci = slot,
            Self::Display(d) => d.pci = slot,
            Self::Console(d) => d.pci = slot,
            Self::Lpc(d) => d.pci = slot,
            Self::ShareFolder(d) => d.pci = slot,
            Self::Passthru(d) => d.pci = slot,
            Self::Audio(d) => d.pci = slot,
            Self::Input(d) => d.pci = slot,
            Self::UsbXhci(d) => d.pci = slot,
        }
    }

    pub fn device_name(&self) -> &str {
        match self {
            Self::Hostbridge { kind, .. } => kind.as_str(),
            Self::Storage(d) => d.controller.as_str(),
            Self::Network(d) => d.model.as_str(),
            Self::Display(_) => "fbuf",
            Self::Console(_) => "virtio-console",
            Self::Lpc(_) => "lpc",
            Self::ShareFolder(_) => "virtio-9p",
            Self::Passthru(_) => "passthru",
            Self::Audio(_) => "hda",
            Self::Input(_) => "virtio-input",
            Self::UsbXhci(_) => "xhci",
            Self::Rng { .. } => "virtio-rnd",
        }
    }

    pub fn summary(&self) -> String {
        match self {
            Self::Hostbridge { kind, .. } => kind.as_str().to_string(),
            Self::Storage(d) => {
                if d.size_gb > 0 {
                    format!("{} · {} GB · {}", d.backend_type, d.size_gb, d.path)
                } else {
                    format!("{} · {}", d.backend_type, d.path)
                }
            }
            Self::Network(d) => format!("{} · {} · MTU {}", d.backend, d.mac, d.mtu),
            Self::Display(d) => format!("{}x{} · vga={} · {}", d.width, d.height, d.vga, d.tcp),
            Self::Console(d) => format!("{} -> {}", d.name, d.path),
            Self::Lpc(d) => format!(
                "bootrom={} · com1={}",
                d.bootrom,
                if d.com1.is_empty() { "off" } else { &d.com1 }
            ),
            Self::ShareFolder(d) => {
                format!(
                    "{} -> {}{}",
                    d.sharename,
                    d.path,
                    if d.ro { " (RO)" } else { "" }
                )
            }
            Self::Passthru(d) => {
                if d.pptdev.is_empty() {
                    format!("{}/{}/{}", d.bus, d.slot, d.func)
                } else {
                    d.pptdev.clone()
                }
            }
            Self::Audio(d) => format!("play={} · rec={}", d.play, d.rec),
            Self::Input(d) => d.path.clone(),
            Self::UsbXhci(d) => format!("slot {}: {}", d.slot, d.slot_device),
            Self::Rng { .. } => "VirtIO 硬件熵源".to_string(),
        }
    }
}
