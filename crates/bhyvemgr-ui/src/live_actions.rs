use super::*;
use bhyvemgr_core::sys::lifecycle::{daemon_pid, delete_vm, stop_vm};
use futures::StreamExt;
use iced_runtime::Action;

/// Execute the output of a headless Iced task; the wizard and lifecycle actions
/// use ordinary futures, so no window or subscription runtime is needed.
async fn task_output(task: Task<Message>) -> Result<Message, String> {
    let stream = iced_runtime::task::into_stream(task).ok_or("action returned no task")?;
    tokio::time::timeout(Duration::from_secs(90), async move {
        let mut stream = stream;
        match stream.next().await {
            Some(Action::Output(message)) => Ok(message),
            _ => Err("action did not produce a message".into()),
        }
    })
    .await
    .map_err(|_| "action timed out".to_owned())?
}

async fn start(app: &mut App, vm_id: &str) -> Result<(), String> {
    let mut result = task_output(app.update(Message::StartVm)).await?;
    if let Message::StartVmDone(id, Err(error)) = &mut result {
        return Err(format!("start of {id} failed: {error}"));
    }
    drop(app.update(result));
    if !app
        .current_vm()
        .is_some_and(|vm| vm.vm_id == vm_id && vm.state == VmState::Running && vm.pid.is_some())
    {
        return Err(format!("UI did not report running: {}", app.status_banner));
    }
    Ok(())
}

async fn force(app: &mut App, vm_id: &str) -> Result<(), String> {
    drop(app.update(Message::OpenForceConfirm));
    if !matches!(&app.active_modal, ActiveModal::ForceConfirm(id) if id == vm_id) {
        return Err("force confirmation did not target the test VM".into());
    }
    let mut result = task_output(app.update(Message::StopVm(true))).await?;
    if let Message::StopVmDone(id, Err(error)) = &mut result {
        return Err(format!("stop of {id} failed: {error}"));
    }
    drop(app.update(result));
    if !app
        .current_vm()
        .is_some_and(|vm| vm.vm_id == vm_id && vm.state == VmState::Stopped && vm.pid.is_none())
    {
        return Err(format!("UI did not report stopped: {}", app.status_banner));
    }
    Ok(())
}

#[tokio::test]
#[ignore = "requires exclusive FreeBSD daemon access and creates one uniquely named disposable VM"]
async fn wizard_creates_multicore_vm_and_force_stops_without_deleting_disk() -> Result<(), String> {
    let mut cfg = AppConfig::load_or_default();
    cfg.use_dnsmasq = false;
    cfg.use_pf = false;
    cfg.bridge_interface.clear();
    let client = daemon_client();
    client.connect(None).await.map_err(|err| err.to_string())?;
    let (mut app, startup) = App::new(cfg.clone(), false);
    drop(startup);
    app.daemon_connected = true;
    app.connecting = false;
    app.vms = load_all_vms(&cfg);

    let token = Uuid::new_v4().simple().to_string();
    let vm_id = format!("rsui{}", &token[..12]);
    let description = format!("Disposable UI test {token}");
    let root = Path::new(&cfg.vm_path).join(&vm_id);
    if app.id_in_use(&vm_id)
        || client.is_registered(&vm_id).await
        || daemon_pid(client, &cfg, &vm_id).await?.is_some()
    {
        return Err("generated test identity is already in use".into());
    }

    drop(app.update(Message::OpenCreateWizard));
    if !matches!(app.active_modal, ActiveModal::CreateWizard) {
        return Err(format!("wizard could not open: {}", app.status_banner));
    }
    for input in [
        WizardMsg::RawName(vm_id.clone()),
        WizardMsg::Description(description.clone()),
        WizardMsg::Cpus("2".into()),
        WizardMsg::MemoryMb("512".into()),
        WizardMsg::DiskSizeGb("1".into()),
        WizardMsg::Storage(StorageBackendType::ImageFile),
        WizardMsg::WaitVnc(true),
    ] {
        drop(app.update(Message::Wizard(input)));
    }

    let outcome = async {
        let result = task_output(app.update(Message::Wizard(WizardMsg::Submit))).await?;
        if let Message::WizardCreateDone(Err(error)) = &result {
            return Err(error.clone());
        }
        drop(app.update(result));
        if !app.current_vm().is_some_and(|vm| {
            vm.vm_id == vm_id && vm.meta.description == description && vm.load_error.is_none()
        }) {
            return Err(format!(
                "wizard did not select its own VM: {}",
                app.status_banner
            ));
        }

        let raw = std::fs::read_to_string(root.join("bhyve_config.conf"))
            .map_err(|err| err.to_string())?;
        for setting in ["cpus=2", "cores=2", "sockets=1", "memory.size=512M"] {
            if !raw.lines().any(|line| line == setting) {
                return Err(format!("wizard config is missing {setting}"));
            }
        }
        let disk = root.join("disk0.img");
        if disk.metadata().map_err(|err| err.to_string())?.len() != 1 << 30 {
            return Err("wizard did not create the 1 GiB disposable disk".into());
        }
        start(&mut app, &vm_id).await?;
        force(&mut app, &vm_id).await?;
        if daemon_pid(client, &cfg, &vm_id).await?.is_some()
            || Path::new("/dev/vmm").join(&vm_id).exists()
            || disk.metadata().map_err(|err| err.to_string())?.len() != 1 << 30
        {
            return Err("forced stop did not release the VM or preserve its disk".into());
        }
        start(&mut app, &vm_id).await?;
        force(&mut app, &vm_id).await?;
        Ok(())
    }
    .await;

    // Cleanup is limited to this identity and only if our wizard's metadata
    // proves ownership, including when an action fails after creation.
    if root.exists() {
        let meta = VmMeta::load_from_file(&root.join(format!("{vm_id}.conf")), &vm_id)
            .map_err(|err| format!("cannot establish cleanup ownership for {vm_id}: {err}"))?;
        if meta.name != vm_id || meta.description != description {
            return Err(format!("cleanup identity changed for {vm_id}"));
        }
        let mut vm = load_all_vms(&cfg)
            .into_iter()
            .find(|vm| vm.vm_id == vm_id)
            .ok_or("cannot reload disposable VM for cleanup")?;
        vm.pid = daemon_pid(client, &cfg, &vm_id).await?;
        stop_vm(client, &cfg, &vm, true).await?;
        delete_vm(client, &cfg, &vm_id).await?;
        if root.exists() {
            return Err("disposable VM directory remains after cleanup".into());
        }
    }
    outcome
}

#[tokio::test]
#[ignore = "requires exclusive FreeBSD daemon access and an existing host bridge; creates a disposable VM and TAP"]
async fn wizard_bridges_tap_and_edits_attachment() -> Result<(), String> {
    use bhyvemgr_core::sys::freebsd::{bridge_interfaces, bridge_members};

    let mut cfg = AppConfig::load_or_default();
    cfg.use_dnsmasq = false;
    cfg.use_pf = false;
    let bridges = bridge_interfaces();
    let bridge = if bridges.contains(&cfg.bridge_interface) {
        cfg.bridge_interface.clone()
    } else {
        bridges.first().cloned().ok_or("no existing host bridge")?
    };
    // Use explicit per-NIC attachment rather than the global fallback.
    cfg.bridge_interface.clear();
    let mut baseline = HashMap::new();
    for name in &bridges {
        let members = bridge_members(name)?.into_iter().collect::<HashSet<_>>();
        baseline.insert(name.clone(), members);
    }
    let existing_interfaces: HashSet<_> = interfaces().into_iter().map(|(name, _)| name).collect();

    let client = daemon_client();
    client.connect(None).await.map_err(|err| err.to_string())?;
    let (mut app, startup) = App::new(cfg.clone(), false);
    drop(startup);
    app.daemon_connected = true;
    app.connecting = false;
    app.vms = load_all_vms(&cfg);
    app.bridges = bridges.clone();

    let token = Uuid::new_v4().simple().to_string();
    let vm_id = format!("rsbridge{}", &token[..12]);
    let description = format!("Disposable bridge UI test {token}");
    let root = Path::new(&cfg.vm_path).join(&vm_id);
    if root.exists()
        || app.id_in_use(&vm_id)
        || client.is_registered(&vm_id).await
        || daemon_pid(client, &cfg, &vm_id).await?.is_some()
    {
        return Err("generated test identity is already in use".into());
    }

    drop(app.update(Message::OpenCreateWizard));
    if !matches!(app.active_modal, ActiveModal::CreateWizard) {
        return Err(format!("wizard could not open: {}", app.status_banner));
    }
    for input in [
        WizardMsg::RawName(vm_id.clone()),
        WizardMsg::Description(description.clone()),
        WizardMsg::Cpus("2".into()),
        WizardMsg::MemoryMb("512".into()),
        WizardMsg::DiskSizeGb("1".into()),
        WizardMsg::Storage(StorageBackendType::ImageFile),
        WizardMsg::WaitVnc(true),
        WizardMsg::NetworkAttachment(NetworkAttachment::Bridged(bridge.clone())),
    ] {
        drop(app.update(Message::Wizard(input)));
    }

    let check_members = |tap: &str, joined: bool| -> Result<(), String> {
        for (name, before) in &baseline {
            let mut expected = before.clone();
            if joined && name == &bridge {
                expected.insert(tap.to_owned());
            }
            let actual = bridge_members(name)?.into_iter().collect::<HashSet<_>>();
            if actual != expected {
                return Err(format!(
                    "unexpected membership of {name}: expected {expected:?}, found {actual:?}"
                ));
            }
        }
        Ok(())
    };
    let mut owned_tap = None;
    let outcome = async {
        let result = task_output(app.update(Message::Wizard(WizardMsg::Submit))).await?;
        if let Message::WizardCreateDone(Err(error)) = &result {
            return Err(error.clone());
        }
        drop(app.update(result));
        let vm = app
            .current_vm()
            .filter(|vm| {
                vm.vm_id == vm_id && vm.meta.description == description && vm.load_error.is_none()
            })
            .ok_or("wizard did not select its own disposable VM")?;
        let mut nics = vm
            .bhyve
            .devices
            .iter()
            .enumerate()
            .filter_map(|(index, dev)| {
                if let BhyveDevice::Network(nic) = dev {
                    Some((index, nic))
                } else {
                    None
                }
            });
        let (index, nic) = nics.next().ok_or("wizard did not create a NIC")?;
        if nics.next().is_some() || existing_interfaces.contains(&nic.backend) {
            return Err("test requires one new, unused TAP".into());
        }
        let tap = nic.backend.clone();
        owned_tap = Some(tap.clone());
        if root
            .join("disk0.img")
            .metadata()
            .map_err(|err| err.to_string())?
            .len()
            != 1 << 30
        {
            return Err("disposable disk is not 1 GiB".into());
        }

        for (phase, attachment) in [
            NetworkAttachment::Bridged(bridge.clone()),
            NetworkAttachment::Isolated,
            NetworkAttachment::Bridged(bridge.clone()),
        ]
        .into_iter()
        .enumerate()
        {
            if phase > 0 {
                drop(app.update(Message::SelectDevice(index)));
                drop(app.update(Message::EditDevice(
                    index,
                    DeviceFieldMsg::NetworkAttachment(attachment.clone()),
                )));
                let saved = task_output(app.update(Message::SaveBhyveConfig)).await?;
                if let Message::HardwareSaved(_, Err(error)) = &saved {
                    return Err(error.clone());
                }
                drop(app.update(saved));
            }
            let loaded = task_output(app.update(Message::ReloadVms)).await?;
            drop(app.update(loaded));
            let vm = app
                .current_vm()
                .filter(|vm| vm.vm_id == vm_id)
                .ok_or("disposable VM missing after reload")?;
            if !matches!(vm.bhyve.devices.get(index), Some(BhyveDevice::Network(nic))
                if nic.backend == tap && nic.attachment == attachment)
            {
                return Err(format!("NIC attachment did not persist at phase {phase}"));
            }
            start(&mut app, &vm_id).await?;
            if !interfaces().iter().any(|(name, _)| name == &tap) {
                return Err(format!("TAP {tap} missing after start"));
            }
            check_members(&tap, matches!(attachment, NetworkAttachment::Bridged(_)))?;
            force(&mut app, &vm_id).await?;
            if interfaces().iter().any(|(name, _)| name == &tap) {
                return Err(format!("TAP {tap} remained after forced stop"));
            }
            check_members(&tap, false)?;
        }
        Ok(())
    }
    .await;

    if root.exists() {
        let meta = VmMeta::load_from_file(&root.join(format!("{vm_id}.conf")), &vm_id)
            .map_err(|err| format!("cannot establish cleanup ownership for {vm_id}: {err}"))?;
        if meta.name != vm_id || meta.description != description {
            return Err(format!("cleanup identity changed for {vm_id}"));
        }
        let mut vm = load_all_vms(&cfg)
            .into_iter()
            .find(|vm| vm.vm_id == vm_id)
            .ok_or("cannot reload disposable VM for cleanup")?;
        vm.pid = daemon_pid(client, &cfg, &vm_id).await?;
        stop_vm(client, &cfg, &vm, true).await?;
        delete_vm(client, &cfg, &vm_id).await?;
        if root.exists() {
            return Err("disposable VM directory remains after cleanup".into());
        }
    }
    if let Some(tap) = owned_tap {
        if interfaces().iter().any(|(name, _)| name == &tap) {
            return Err(format!("disposable TAP {tap} remains after cleanup"));
        }
        check_members(&tap, false)?;
    }
    outcome
}
