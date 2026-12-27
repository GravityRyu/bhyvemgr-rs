use crate::config::bhyve_conf::BhyveConfig;
use crate::config::pf_rules::VmPfRules;
use crate::config::vm_meta::VmMeta;
use crate::model::device::{BhyveDevice, PciSlot};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VmState {
    Stopped,
    Starting,
    Running,
    Stopping,
    Rebooting,
    CleaningUp,
    Halted,
    TripleFault,
    Exited,
    Suspended,
    Exception,
}

impl VmState {
    pub fn is_running(self) -> bool {
        matches!(
            self,
            Self::Running | Self::Starting | Self::Stopping | Self::Rebooting | Self::CleaningUp
        )
    }

    pub fn is_transition(self) -> bool {
        self.is_running() && self != Self::Running
    }

    pub fn from_daemon_str(s: &str) -> Self {
        match s {
            "vmRunning" => Self::Running,
            "vmRebooted" => Self::Rebooting,
            "vmPowerOff" => Self::Stopped,
            "vmHalted" => Self::Halted,
            "vmTripleFault" => Self::TripleFault,
            "vmExited" => Self::Exited,
            "vmSuspended" => Self::Suspended,
            "vmException" => Self::Exception,
            _ => Self::Stopped,
        }
    }

    pub fn label_zh(self) -> &'static str {
        match self {
            Self::Stopped => "已关机",
            Self::Starting => "启动中",
            Self::Running => "运行中",
            Self::Stopping => "关机中",
            Self::Rebooting => "重启中",
            Self::CleaningUp => "清理中",
            Self::Halted => "已停止",
            Self::TripleFault => "异常 (TripleFault)",
            Self::Exited => "已退出",
            Self::Suspended => "已挂起",
            Self::Exception => "启动异常",
        }
    }
}

/// Normalize user input into:
/// - `vm_id`: lowercase alphanumeric, at most 63 bytes for the cloud-init hostname.
/// - `display_name`: uppercase (`UPSTAR`), persisted in `<vm_id>.conf` (`display_name=...`) and shown in GUI.
pub fn normalize_vm_names(raw: &str) -> Result<(String, String), String> {
    let trimmed = raw.trim();
    if !trimmed
        .as_bytes()
        .first()
        .is_some_and(u8::is_ascii_alphanumeric)
    {
        return Err("名称必须以英文字母或数字开头".into());
    }
    if trimmed.len() > 64
        || !trimmed
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, ' ' | '.' | '-' | '_'))
    {
        return Err("名称最多 64 字符，仅可用英文字母、数字、空格及 ._-".into());
    }
    let display_name = trimmed.to_ascii_uppercase();
    let vm_id: String = trimmed
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_lowercase())
        .collect();
    if vm_id.len() > 63 {
        return Err("底层标识最多 63 个字符".into());
    }
    Ok((vm_id, display_name))
}

pub fn daemon_safe_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 64
        && value
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
}

pub fn valid_disk_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 64
        && value
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"-_".contains(&b))
}

pub fn suggest_id(id: &str, occupied: impl Fn(&str) -> bool) -> String {
    (2u32..)
        .map(|index| {
            let suffix = index.to_string();
            format!("{}{suffix}", &id[..id.len().min(63 - suffix.len())])
        })
        .find(|proposal| !occupied(proposal))
        .expect("finite set of VM IDs")
}

#[derive(Debug, Clone)]
pub struct ZfsSnapshotItem {
    pub full_name: String,
    pub used: String,
    pub creation: String,
    pub referenced: String,
}

#[derive(Debug, Clone)]
pub struct VmSession {
    /// Lowercase alphanumeric ID used on disk & bhyvemgrd (`^[a-z0-9]{1,64}$`).
    pub vm_id: String,
    pub meta: VmMeta,
    pub bhyve: BhyveConfig,
    pub pf_rules: VmPfRules,
    pub dataset: Option<String>,
    pub snapshots: Vec<ZfsSnapshotItem>,
    pub state: VmState,
    pub pid: Option<u32>,
    pub load_error: Option<String>,
}

impl VmSession {
    pub fn legacy_id(&self) -> bool {
        !daemon_safe_id(&self.vm_id)
    }

    pub fn orphan(vm_id: String) -> Self {
        Self {
            bhyve: BhyveConfig::new_empty(&vm_id),
            vm_id,
            meta: VmMeta::default(),
            pf_rules: VmPfRules::default(),
            dataset: None,
            snapshots: Vec::new(),
            state: VmState::Stopped,
            pid: None,
            load_error: Some("磁盘上找不到配置".into()),
        }
    }

    pub fn uses_zvol(&self) -> bool {
        self.bhyve.devices.iter().any(|device| {
            matches!(device,
            BhyveDevice::Storage(disk) if disk.path.starts_with("/dev/zvol/"))
        }) || self
            .bhyve
            .extra_raw
            .values()
            .any(|v| v.starts_with("/dev/zvol/"))
    }

    pub fn display_name(&self) -> String {
        if !self.meta.display_name.trim().is_empty() {
            self.meta.display_name.to_ascii_uppercase()
        } else {
            self.vm_id.to_ascii_uppercase()
        }
    }

    pub fn has_display(&self) -> bool {
        self.bhyve
            .devices
            .iter()
            .any(|d| matches!(d, BhyveDevice::Display(_)))
    }

    pub fn network_backends(&self) -> Vec<String> {
        self.bhyve
            .devices
            .iter()
            .filter_map(|d| match d {
                BhyveDevice::Network(n) => Some(n.backend.clone()),
                _ => None,
            })
            .collect()
    }

    pub fn serial_command(&self) -> Option<String> {
        for d in &self.bhyve.devices {
            if let BhyveDevice::Console(c) = d {
                if !c.path.is_empty() {
                    return Some(format!("nc -U {}", c.path));
                }
            }
        }
        if let Some(device) = self
            .bhyve
            .extra_raw
            .get("lpc.com1.path")
            .or_else(|| self.bhyve.extra_raw.get("console"))
        {
            if let Some(command) = serial_endpoint(device) {
                return Some(command);
            }
        }
        for d in &self.bhyve.devices {
            if let BhyveDevice::Lpc(l) = d {
                if let Some(command) = serial_endpoint(&l.com1) {
                    return Some(command);
                }
            }
        }
        None
    }

    pub fn allocate_next_pci_slot(&self, start: u8) -> Option<PciSlot> {
        (start..=29)
            .flat_map(|slot| (0..=7).map(move |func| PciSlot::new(0, slot, func)))
            .find(|slot| !self.bhyve.slot_in_use(slot))
    }
}

fn serial_endpoint(device: &str) -> Option<String> {
    if let Some(endpoint) = device.strip_prefix("tcp=") {
        let (host, port) = endpoint.rsplit_once(':')?;
        let port = port.parse::<u16>().ok().filter(|&port| port > 0)?;
        let host = host
            .trim_matches(['[', ']'])
            .parse::<std::net::IpAddr>()
            .ok()?;
        return Some(if host.is_ipv6() {
            format!("nc -6 ::1 {port}")
        } else {
            format!("nc 127.0.0.1 {port}")
        });
    }
    let device = device.strip_prefix("/dev/nmdm-")?;
    let prefix = device.strip_suffix('A').unwrap_or(device);
    Some(format!("cu -l /dev/nmdm-{prefix}B"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_new_names_and_preserves_legacy_ids() {
        for (input, id, display) in [
            ("upstar", "upstar", "UPSTAR"),
            ("web-01", "web01", "WEB-01"),
            ("Db_Main", "dbmain", "DB_MAIN"),
            (" a . b ", "ab", "A . B"),
        ] {
            assert_eq!(
                normalize_vm_names(input).unwrap(),
                (id.into(), display.into())
            );
        }
        for input in ["---", ".x", "中文", &"a".repeat(64)] {
            assert!(normalize_vm_names(input).is_err());
        }
        assert!(valid_disk_id("-legacy_2"));
        assert!(!daemon_safe_id("-legacy_2"));
        assert_eq!(suggest_id("web01", |id| id == "web012"), "web013");
    }
}
