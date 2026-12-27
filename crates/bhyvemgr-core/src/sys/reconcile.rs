use std::collections::{BTreeMap, HashSet};
use std::path::Path;

use super::freebsd::load_all_vms;
use super::lifecycle::{cleanup_vm_runtime, daemon_pid, stale_runtime, start_vm};
use crate::config::app_conf::AppConfig;
use crate::ipc::client::BhyvemgrdClient;
use crate::ipc::protocol::DaemonVmEntry;
use crate::model::vm::{VmSession, VmState, valid_disk_id};

pub async fn reconcile(
    client: &BhyvemgrdClient,
    cfg: &AppConfig,
    entries: Vec<DaemonVmEntry>,
    in_progress: &HashSet<String>,
) -> Result<Vec<VmSession>, String> {
    let config = cfg.clone();
    let vms = tokio::task::spawn_blocking(move || load_all_vms(&config))
        .await
        .map_err(|e| e.to_string())?;
    let mut by_id: BTreeMap<_, _> = vms.into_iter().map(|vm| (vm.vm_id.clone(), vm)).collect();
    for entry in entries
        .into_iter()
        .filter(|entry| valid_disk_id(&entry.vmname) && !in_progress.contains(&entry.vmname))
    {
        let id = entry.vmname;
        let vm = by_id
            .entry(id.clone())
            .or_insert_with(|| VmSession::orphan(id));
        let reported = VmState::from_daemon_str(&entry.state);
        vm.pid = daemon_pid(client, cfg, &vm.vm_id).await?;
        vm.state = if vm.pid.is_some() {
            VmState::Running
        } else {
            VmState::Stopped
        };
        if vm.pid.is_some() || vm.load_error.is_some() {
            continue;
        }
        if reported == VmState::Rebooting {
            cleanup_vm_runtime(client, cfg, vm, false).await;
            match start_vm(client, cfg, vm, true).await {
                Ok(pid) => {
                    vm.state = VmState::Running;
                    vm.pid = Some(pid);
                }
                Err(error) => {
                    vm.state = VmState::Exception;
                    tracing::warn!(vm = vm.vm_id, %error, "resume reboot");
                }
            }
        } else if stale_runtime(cfg, vm).await {
            cleanup_vm_runtime(client, cfg, vm, true).await;
        }
    }
    let mut vms: Vec<_> = by_id.into_values().collect();
    for vm in &vms {
        if !in_progress.contains(&vm.vm_id)
            && vm.load_error.is_none()
            && !client.is_registered(&vm.vm_id).await
        {
            if let Err(error) = client.vm_create(&vm.vm_id).await {
                tracing::warn!(vm = vm.vm_id, %error, "register VM found on disk");
            }
        }
    }
    vms.sort_by_key(VmSession::display_name);
    Ok(vms)
}

pub async fn remove_missing(
    client: &BhyvemgrdClient,
    cfg: &AppConfig,
    id: &str,
) -> Result<(), String> {
    if !valid_disk_id(id) {
        return Err("无效的虚拟机 ID".into());
    }
    let vm_dir = Path::new(&cfg.vm_path).join(id);
    if vm_dir.join("bhyve_config.conf").exists()
        || vm_dir.join(format!("{id}.conf")).exists()
        || daemon_pid(client, cfg, id).await?.is_some()
    {
        return Err("虚拟机仍有配置文件或进程，无法仅从清单移除".into());
    }
    client.vm_delete(id).await.map_err(|e| e.to_string())
}
