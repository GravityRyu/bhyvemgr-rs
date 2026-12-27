#![cfg(target_os = "freebsd")]

use std::collections::HashSet;
use std::path::Path;
use std::time::Duration;

use bhyvemgr_core::config::{app_conf::AppConfig, bhyve_conf::BhyveConfig, vm_meta::VmMeta};
use bhyvemgr_core::ipc::client::BhyvemgrdClient;
use bhyvemgr_core::model::{
    device::*,
    vm::{VmSession, VmState},
};
use bhyvemgr_core::sys::{
    freebsd, lifecycle,
    provision::{CloudInitParams, CloudInitSource},
    zfs,
};
use tokio::{io::AsyncReadExt, net::UnixStream};

#[tokio::test]
#[ignore = "requires a FreeBSD ZFS host, UEFI and exclusive access to bhyvemgrd; creates disposable VMs"]
async fn creates_starts_renames_and_cleans_up() -> Result<(), String> {
    let mut config = AppConfig::load_or_default();
    config.use_dnsmasq = false;
    config.use_pf = false;
    if !config.use_zfs || freebsd::check_osreldate() < 1500509 {
        return Err("requires a ZFS-backed VM root and Unix socket framebuffer support".into());
    }
    let client = BhyvemgrdClient::new();
    client.connect(None).await.map_err(|err| err.to_string())?;
    let suffix = uuid::Uuid::new_v4().simple().to_string();
    let original = format!("rscheck{}", &suffix[..10]);
    let renamed = format!("{original}r");
    let mut active = original.clone();
    let root = Path::new(&config.vm_path);
    let mut vm = VmSession {
        vm_id: original.clone(),
        meta: VmMeta {
            name: original.clone(),
            display_name: original.to_ascii_uppercase(),
            config_path: root
                .join(&original)
                .join("bhyve_config.conf")
                .display()
                .to_string(),
            uuid: uuid::Uuid::new_v4().to_string(),
            ..Default::default()
        },
        bhyve: BhyveConfig::new_empty(&original),
        state: VmState::Stopped,
        pid: None,
        load_error: None,
        dataset: None,
        snapshots: Vec::new(),
        pf_rules: Default::default(),
    };
    let dir = root.join(&original);
    vm.bhyve.set_global("bootrom", freebsd::firmware_path());
    vm.bhyve
        .set_global("bootvars", dir.join("uefi-vars.fd").display().to_string());
    vm.bhyve.set_global("cpus", "2");
    vm.bhyve.set_global("cores", "2");
    vm.bhyve.set_global("memory.size", "384M");
    vm.bhyve.set_global("uuid", &vm.meta.uuid);
    vm.bhyve.set_global("x86.vmexit_on_hlt", "true");
    let mac = freebsd::generate_bhyve_mac();
    let existing = freebsd::interfaces()
        .into_iter()
        .map(|(name, _)| name)
        .collect::<HashSet<_>>();
    let reserved = freebsd::load_all_vms(&config)
        .iter()
        .flat_map(|vm| vm.network_backends())
        .collect::<HashSet<_>>();
    let mut available = (0..128)
        .map(|index| format!("tap{index}"))
        .filter(|candidate| !existing.contains(candidate) && !reserved.contains(candidate));
    let tap = available.next().ok_or("no free first tap")?;
    let second_tap = available.next().ok_or("no free second tap")?;
    let second_mac = loop {
        let candidate = freebsd::generate_bhyve_mac();
        if candidate != mac {
            break candidate;
        }
    };
    let bridge = config.bridge_interface.trim().to_owned();
    let second_attachment = if bridge.is_empty() {
        NetworkAttachment::Isolated
    } else {
        NetworkAttachment::Bridged(bridge.clone())
    };
    let bridge_before = if bridge.is_empty() {
        None
    } else {
        Some(
            freebsd::bridge_members(&bridge)?
                .into_iter()
                .collect::<HashSet<_>>(),
        )
    };
    vm.bhyve.devices.extend([
        BhyveDevice::Storage(StorageDevice {
            pci: PciSlot::new(0, 1, 0),
            controller: StorageController::AhciCd,
            path: dir.join("seed.iso").display().to_string(),
            ro: true,
            ..Default::default()
        }),
        BhyveDevice::Storage(StorageDevice {
            pci: PciSlot::new(0, 3, 0),
            controller: StorageController::Nvme,
            backend_type: StorageBackendType::ZfsSparseVolume,
            path: format!("/dev/zvol{}/disk0", dir.display()),
            size_gb: 1,
            ..Default::default()
        }),
        BhyveDevice::Network(NetworkDevice {
            pci: PciSlot::new(0, 10, 0),
            model: NetworkModel::VirtioNet,
            backend: tap.clone(),
            mac: mac.clone(),
            mtu: 1500,
            attachment: Default::default(),
        }),
        BhyveDevice::Network(NetworkDevice {
            pci: PciSlot::new(0, 11, 0),
            model: NetworkModel::VirtioNet,
            backend: second_tap.clone(),
            mac: second_mac,
            mtu: 1500,
            attachment: second_attachment,
        }),
        BhyveDevice::Display(DisplayDevice {
            pci: PciSlot::new(0, 29, 0),
            tcp: format!("unix:{}/vnc.sock", dir.display()),
            width: 1024,
            height: 768,
            vga: "off".into(),
            wait_vnc: true,
            password: String::new(),
        }),
        BhyveDevice::UsbXhci(UsbDevice {
            pci: PciSlot::new(0, 30, 0),
            slot: 1,
            slot_device: "tablet".into(),
        }),
    ]);
    vm.bhyve
        .extra_raw
        .insert("pci.0.31.0.device".into(), "lpc".into());
    vm.bhyve
        .extra_raw
        .insert("lpc.com1.path".into(), format!("/dev/nmdm-{original}.1A"));
    let iso = CloudInitSource::Minimal(CloudInitParams {
        hostname: original.clone(),
        instance_id: vm.meta.uuid.clone(),
        username: "freebsd".into(),
        ssh_pubkey: String::new(),
        mac,
        use_sudo: false,
        use_doas: false,
        static_ipv4: None,
        static_ipv6: None,
    });
    lifecycle::create_vm(&client, &config, &mut vm, None, Some(iso)).await?;
    eprintln!("created {original}");
    let outcome = async {
        let path = dir.join("bhyve_config.conf");
        let rendered = std::fs::read_to_string(&path).map_err(|err| err.to_string())?;
        for setting in ["cpus=2", "cores=2", "sockets=1"] {
            if !rendered.lines().any(|line| line == setting) {
                return Err(format!("created VM configuration is missing {setting}"));
            }
        }
        if !dir.join("cloud-data/network-config").is_file() || !dir.join("seed.iso").is_file() {
            return Err("seed ISO files are missing".into());
        }
        let added = dir.join("disk1.img");
        vm.bhyve.devices.push(BhyveDevice::Storage(StorageDevice {
            pci: PciSlot::new(0, 5, 0),
            controller: StorageController::VirtioBlk,
            path: added.display().to_string(),
            size_gb: 1,
            ..Default::default()
        }));
        lifecycle::save_hardware(&client, &config, &vm).await?;
        if added.metadata().map_err(|e| e.to_string())?.len() != 1 << 30 {
            return Err("hardware editor did not provision the raw image".into());
        }
        // Reproduce the configuration emitted by the old wizard.
        let rendered = std::fs::read_to_string(&path).map_err(|err| err.to_string())?;
        std::fs::write(&path, rendered.replace("sockets=1\n", ""))
            .map_err(|err| err.to_string())?;
        let pid = lifecycle::start_vm(&client, &config, &vm, false).await?;
        let repaired = std::fs::read_to_string(&path).map_err(|err| err.to_string())?;
        if !repaired.lines().any(|line| line == "sockets=1")
            || repaired.replace("sockets=1\n", "") != rendered.replace("sockets=1\n", "")
        {
            return Err("legacy socket repair did not restore the original topology".into());
        }
        eprintln!("started {original}, PID {pid}");
        if !freebsd::interfaces()
            .iter()
            .any(|(name, _)| name == &second_tap)
        {
            return Err("second NIC TAP was not created".into());
        }
        if let Some(before) = &bridge_before {
            let mut expected = before.clone();
            expected.insert(tap.clone());
            expected.insert(second_tap.clone());
            let found = freebsd::bridge_members(&bridge)?
                .into_iter()
                .collect::<HashSet<_>>();
            if found != expected {
                return Err(format!(
                    "first and second NIC bridge membership incorrect: {found:?}"
                ));
            }
        }
        let mut vnc = UnixStream::connect(dir.join("vnc.sock"))
            .await
            .map_err(|err| err.to_string())?;
        let mut greeting = [0; 12];
        tokio::time::timeout(Duration::from_secs(3), vnc.read_exact(&mut greeting))
            .await
            .map_err(|err| err.to_string())?
            .map_err(|err| err.to_string())?;
        if !greeting.starts_with(b"RFB ") {
            return Err("no VNC RFB greeting".into());
        }
        drop(vnc);
        lifecycle::stop_vm(&client, &config, &vm, true).await?;
        if freebsd::check_vm_pid(&config, &original).is_some()
            || dir.join("vnc.sock").exists()
            || Path::new("/dev/vmm").join(&original).exists()
            || freebsd::interfaces()
                .iter()
                .any(|(name, _)| name == &tap || name == &second_tap)
        {
            return Err("forced stop left a VM device or tap".into());
        }
        client
            .zfs_create_snapshot(&original, "smoke")
            .await
            .map_err(|err| err.to_string())?;
        if zfs::list_vm_snapshots(&config.vm_path, &original).is_empty() {
            return Err("snapshot was not listed".into());
        }
        lifecycle::rename_vm(&client, &config, &vm, &renamed).await?;
        active.clone_from(&renamed);
        vm = freebsd::load_all_vms(&config)
            .into_iter()
            .find(|vm| vm.vm_id == renamed)
            .ok_or("renamed VM not listed")?;
        lifecycle::start_vm(&client, &config, &vm, false).await?;
        lifecycle::stop_vm(&client, &config, &vm, false).await?;
        eprintln!("renamed and restarted {renamed}, then shut it down");
        Ok(())
    }
    .await;
    if freebsd::check_vm_pid(&config, &active).is_some() {
        lifecycle::stop_vm(&client, &config, &vm, true).await?;
    }
    let cleanup = lifecycle::delete_vm(&client, &config, &active).await;
    outcome.and(cleanup)?;
    if root.join(&active).exists() {
        return Err("test VM directory was left behind".into());
    }
    if freebsd::interfaces()
        .iter()
        .any(|(name, _)| name == &tap || name == &second_tap)
    {
        return Err("test TAP left behind".into());
    }
    if let Some(before) = bridge_before {
        let after = freebsd::bridge_members(&bridge)?
            .into_iter()
            .collect::<HashSet<_>>();
        if after != before {
            return Err("bridge membership changed after cleanup".into());
        }
    }
    Ok(())
}
