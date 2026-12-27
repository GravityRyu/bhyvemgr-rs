use std::collections::BTreeMap;
use std::str::FromStr;

use bhyvemgr_core::config::{bhyve_conf::BhyveConfig, pf_rules::VmPfRules, vm_meta::VmMeta};
use bhyvemgr_core::model::{
    device::{BhyveDevice, PciSlot, StorageController},
    vm::VmSession,
};

#[derive(Clone, Copy)]
pub enum EditSection {
    Meta,
    Hardware,
    Firewall,
}

#[derive(Default)]
pub struct VmDraft {
    pub meta: Option<VmMeta>,
    hardware: Option<BhyveConfig>,
    pub firewall: Option<(bool, bool, VmPfRules)>,
    pub inputs: DeviceInputs,
}

impl VmDraft {
    pub fn remember(&mut self, section: EditSection, vm: &VmSession) {
        match section {
            EditSection::Meta => {
                self.meta.get_or_insert_with(|| vm.meta.clone());
            }
            EditSection::Hardware => {
                self.hardware.get_or_insert_with(|| vm.bhyve.clone());
            }
            EditSection::Firewall => {
                self.firewall
                    .get_or_insert_with(|| (vm.meta.nat, vm.meta.pf, vm.pf_rules.clone()));
            }
        }
    }

    pub fn clear(&mut self, section: EditSection) {
        match section {
            EditSection::Meta => self.meta = None,
            EditSection::Hardware => {
                self.hardware = None;
                self.inputs = DeviceInputs::default();
            }
            EditSection::Firewall => self.firewall = None,
        }
    }

    pub fn restore(self, vm: &mut VmSession) {
        if let Some(mut meta) = self.meta {
            (meta.nat, meta.pf) = (vm.meta.nat, vm.meta.pf);
            vm.meta = meta;
        }
        if let Some(hardware) = self.hardware {
            vm.bhyve = hardware;
        }
        if let Some((nat, pf, rules)) = self.firewall {
            (vm.meta.nat, vm.meta.pf) = (nat, pf);
            vm.pf_rules = rules;
        }
    }

    pub fn overlay(&mut self, current: &VmSession, fresh: &mut VmSession) {
        if self.meta.is_some() {
            self.meta = Some(fresh.meta.clone());
            let flags = (fresh.meta.nat, fresh.meta.pf);
            fresh.meta = current.meta.clone();
            (fresh.meta.nat, fresh.meta.pf) = flags;
        }
        if self.hardware.is_some() {
            self.hardware = Some(fresh.bhyve.clone());
            fresh.bhyve = current.bhyve.clone();
        }
        if self.firewall.is_some() {
            self.firewall = Some((fresh.meta.nat, fresh.meta.pf, fresh.pf_rules.clone()));
            (fresh.meta.nat, fresh.meta.pf) = (current.meta.nat, current.meta.pf);
            fresh.pf_rules = current.pf_rules.clone();
        }
    }

    pub fn is_empty(&self) -> bool {
        self.meta.is_none() && self.hardware.is_none() && self.firewall.is_none()
    }
}

#[derive(Default)]
pub struct DeviceInputs(BTreeMap<(usize, &'static str), String>);

impl DeviceInputs {
    pub fn put(&mut self, index: usize, key: &'static str, value: String) {
        self.0.insert((index, key), value);
    }

    pub fn get(&self, index: usize, key: &'static str) -> Option<&str> {
        self.0.get(&(index, key)).map(String::as_str)
    }

    pub fn remove_device(&mut self, removed: usize) {
        self.0 = std::mem::take(&mut self.0)
            .into_iter()
            .filter_map(|((index, key), value)| {
                (index != removed).then(|| ((index - usize::from(index > removed), key), value))
            })
            .collect();
    }

    pub fn apply(&self, config: &mut BhyveConfig) -> Result<(), String> {
        let mut moves = BTreeMap::new();
        for (&(index, key), input) in &self.0 {
            let Some(device) = config.devices.get_mut(index) else {
                continue;
            };
            let input = input.trim();
            let error = || format!("设备 {} 的 {} 格式无效", device.pci(), key);
            let pci = *device.pci();
            if key == "PCI" {
                moves.insert(index, PciSlot::from_str(input).map_err(|_| error())?);
                continue;
            }
            let error = || format!("设备 {pci} 的 {key} 须为有效整数");
            match device {
                BhyveDevice::Storage(disk) => match key {
                    "容量" if disk.controller != StorageController::AhciCd => {
                        disk.size_gb = input
                            .parse::<u64>()
                            .ok()
                            .filter(|&size| (1..=(i64::MAX as u64 >> 30)).contains(&size))
                            .ok_or_else(error)?;
                    }
                    "nmrr" if disk.controller == StorageController::AhciHd => {
                        disk.nmrr = optional_number(input).ok_or_else(error)?;
                    }
                    key if disk.controller == StorageController::Nvme => match key {
                        "maxq" => disk.maxq = input.parse().map_err(|_| error())?,
                        "qsz" => disk.qsz = input.parse().map_err(|_| error())?,
                        "ioslots" => disk.ioslots = input.parse().map_err(|_| error())?,
                        "sectsz" => disk.sectsz = input.parse().map_err(|_| error())?,
                        "eui64" => disk.eui64 = optional_number(input).ok_or_else(error)?,
                        "ram" => disk.ram_mb = optional_number(input).ok_or_else(error)?,
                        _ => {}
                    },
                    _ => {}
                },
                BhyveDevice::Network(nic) if key == "mtu" => {
                    nic.mtu = input
                        .parse()
                        .ok()
                        .filter(|&mtu| mtu > 0)
                        .ok_or_else(error)?;
                }
                _ => {}
            }
        }
        config.move_devices(&moves)
    }
}

fn optional_number<T: FromStr + Default>(input: &str) -> Option<T> {
    if input.is_empty() {
        Some(T::default())
    } else {
        input.parse().ok()
    }
}
