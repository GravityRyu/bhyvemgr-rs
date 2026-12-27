use std::fs;
use std::os::unix::fs::{FileTypeExt, OpenOptionsExt};
use std::path::Path;
use std::time::Duration;

use tokio::process::Command;

use crate::config::app_conf::{AppConfig, BHYVEMGRD_GROUP, atomic_write};
use crate::config::bhyve_conf::BhyveConfig;
use crate::config::vm_meta::VmMeta;
use crate::ipc::client::{BhyvemgrdClient, IpcError, managed_backend};
use crate::model::device::{
    BhyveDevice, NetworkAttachment, NetworkDevice, StorageBackendType, StorageController,
};
use crate::model::vm::{VmSession, daemon_safe_id, normalize_vm_names, suggest_id};
use crate::sys::freebsd::{
    UEFI_VARS, bridge_interfaces_checked, bridge_members, check_osreldate, check_vm_pid,
    current_username, ere_literal, vm_pid_pattern,
};
use crate::sys::provision::{CloudInitSource, provision_seed};

pub async fn start_vm(
    client: &BhyvemgrdClient,
    cfg: &AppConfig,
    vm: &VmSession,
    reboot: bool,
) -> Result<u32, String> {
    if daemon_pid(client, cfg, &vm.vm_id).await?.is_some() {
        return Err("虚拟机已在运行".into());
    }
    let vm_dir = Path::new(&cfg.vm_path).join(&vm.vm_id);
    let mut vm = VmSession {
        // Apply the last saved hardware settings, and retain the settings used at launch
        // independently of any unsaved edits in the UI.
        bhyve: BhyveConfig::load_from_file(&vm_dir.join("bhyve_config.conf"), &vm.vm_id)
            .map_err(|e| e.to_string())?,
        meta: VmMeta::load_from_file(&vm_dir.join(format!("{}.conf", vm.vm_id)), &vm.vm_id)
            .map_err(|e| e.to_string())?,
        ..vm.clone()
    };
    if vm.bhyve.name != vm.vm_id {
        return Err("bhyve_config.conf 中的 name 与底层标识不一致".into());
    }
    validate_network_attachments(&vm).await?;
    vm.bhyve
        .repair_legacy_socket_count(&vm_dir.join("bhyve_config.conf"))
        .map_err(|e| e.to_string())?;
    let mut created_taps = Vec::new();
    let result = async {
        if daemon_safe_id(&vm.vm_id) && cfg.use_dnsmasq {
            if let Err(error) = super::dnsmasq::assign(client, cfg, &mut vm).await {
                tracing::warn!(vm = vm.vm_id, %error, "dnsmasq");
            }
        }
        if vm
            .bhyve
            .devices
            .iter()
            .any(|d| matches!(d, BhyveDevice::Console(_)))
        {
            let dir = vm_dir.join("vtcon");
            if !dir.is_dir() {
                client
                    .fs_mkdir(
                        &dir.to_string_lossy(),
                        &current_username(),
                        BHYVEMGRD_GROUP,
                        "750",
                    )
                    .await
                    .map_err(|e| e.to_string())?;
            }
        }
        prepare_swtpm(client, cfg, &vm).await?;
        if !client.is_registered(&vm.vm_id).await {
            client
                .vm_create(&vm.vm_id)
                .await
                .map_err(|e| e.to_string())?;
        }
        for (index, nic) in vm
            .bhyve
            .devices
            .iter()
            .filter_map(|device| match device {
                BhyveDevice::Network(nic) => Some(nic),
                _ => None,
            })
            .enumerate()
        {
            let backend = &nic.backend;
            if !managed_backend(backend) {
                continue;
            }
            let explicit = nic.attachment != NetworkAttachment::Auto;
            let existed = if let Some(description) = interface_description(backend).await {
                let owner = description.trim_matches('"').strip_suffix(" VM");
                if owner.is_some_and(|owner| owner != vm.vm_id)
                    || (explicit && owner != Some(vm.vm_id.as_str()))
                {
                    return Err(format!("网卡后端 {backend} 未归属当前虚拟机 {}", vm.vm_id));
                }
                true
            } else {
                client
                    .network_create_device(backend, &vm.vm_id, "")
                    .await
                    .map_err(|e| e.to_string())?;
                created_taps.push(backend.clone());
                false
            };
            if explicit
                && !interface_description(backend)
                    .await
                    .is_some_and(|desc| desc.trim_matches('"') == format!("{} VM", vm.vm_id))
            {
                return Err(format!("网卡后端 {backend} 未归属当前虚拟机 {}", vm.vm_id));
            }
            match &nic.attachment {
                NetworkAttachment::Auto
                    if !existed && index == 0 && !cfg.bridge_interface.is_empty() =>
                {
                    client
                        .network_attach_bridge(&cfg.bridge_interface, backend)
                        .await
                        .map_err(|e| e.to_string())?;
                }
                NetworkAttachment::Auto => {}
                NetworkAttachment::Isolated => {
                    verify_attachment(nic)?;
                }
                NetworkAttachment::Bridged(bridge) => {
                    if !verify_attachment(nic)? {
                        client
                            .network_attach_bridge(bridge, backend)
                            .await
                            .map_err(|e| e.to_string())?;
                    }
                    if !verify_attachment(nic)? {
                        return Err(format!("{backend} 未加入网桥 {bridge}"));
                    }
                }
            }
        }
        if cfg.use_pf && daemon_safe_id(&vm.vm_id) {
            for (kind, enabled) in pf_flags(&vm) {
                let file = vm_dir.join("pf").join(format!("{kind}.rules"));
                if enabled && file.is_file() {
                    client
                        .pf_load_rules(&vm.vm_id, kind)
                        .await
                        .map_err(|e| e.to_string())?;
                }
            }
        }
        client
            .vm_start(&vm.vm_id, reboot)
            .await
            .map_err(|e| e.to_string())?;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
        while tokio::time::Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(100)).await;
            if let Some(pid) = daemon_pid(client, cfg, &vm.vm_id).await? {
                // bhyve can set its process title before opening the viewer sockets.
                tokio::time::sleep(Duration::from_millis(250)).await;
                if check_vm_pid(cfg, &vm.vm_id) != Some(pid) {
                    continue;
                }
                for path in vm_socket_paths(&vm, &vm_dir) {
                    if is_socket(&path) {
                        let _ = client
                            .fs_chown(&path, &current_username(), BHYVEMGRD_GROUP)
                            .await;
                        let _ = client.fs_chmod(&path, "750").await;
                    }
                }
                return Ok(pid);
            }
        }
        Err("bhyve 未保持运行；请检查宿主机的 bhyvemgrd 日志".into())
    }
    .await;
    if result.is_err() && check_vm_pid(cfg, &vm.vm_id).is_none() {
        for nic in created_taps {
            if interface_description(&nic)
                .await
                .is_some_and(|desc| desc.trim_matches('"') == format!("{} VM", vm.vm_id))
            {
                let _ = client.network_destroy_device(&nic).await;
            }
        }
        if reboot {
            cleanup_vm_runtime(client, cfg, &vm, true).await;
        } else {
            clean_runtime(client, cfg, &vm, false, true).await;
        }
    }
    result
}

pub async fn stop_vm(
    client: &BhyvemgrdClient,
    cfg: &AppConfig,
    vm: &VmSession,
    force: bool,
) -> Result<(), String> {
    stop_vm_with_escalation(client, cfg, vm, force, std::future::pending()).await
}

/// A graceful stop can be escalated while it waits for the guest. Only this
/// operation owns cleanup, even if the exit and escalation arrive together.
pub async fn stop_vm_with_escalation(
    client: &BhyvemgrdClient,
    cfg: &AppConfig,
    vm: &VmSession,
    force: bool,
    escalate: impl Future<Output = ()>,
) -> Result<(), String> {
    if force && vm.legacy_id() {
        return Err("请先重命名旧式 ID".into());
    }
    let Some(pid) = daemon_pid(client, cfg, &vm.vm_id).await? else {
        cleanup_vm_runtime(client, cfg, vm, true).await;
        return Ok(());
    };
    if vm.pid.is_some_and(|expected| expected != pid) {
        return Err("虚拟机进程已更换；请重新确认要停止的实例".into());
    }
    if !force {
        if let Err(error) = client.process_kill_pid(pid, "-SIGTERM").await {
            if daemon_pid(client, cfg, &vm.vm_id).await?.is_none() {
                cleanup_vm_runtime(client, cfg, vm, true).await;
                return Ok(());
            }
            return Err(error.to_string());
        }
        tokio::select! {
            biased;
            result = wait_for_vm_exit(client, cfg, vm, Duration::from_secs(60)) => {
                if !result? { return Err("等待关机超时，虚拟机仍在运行；可选择强制关机".into()); }
                cleanup_vm_runtime(client, cfg, vm, true).await;
                return Ok(());
            }
            () = escalate => {}
        }
    }
    if vm.legacy_id() {
        return Err("请先重命名旧式 ID".into());
    }
    match daemon_pid(client, cfg, &vm.vm_id).await? {
        Some(current) if current == pid => {
            if let Err(error) = client.process_kill_pid(pid, "-SIGKILL").await {
                if daemon_pid(client, cfg, &vm.vm_id).await?.is_some() {
                    return Err(error.to_string());
                }
            }
            if !wait_for_vm_exit(client, cfg, vm, Duration::from_secs(10)).await? {
                return Err("等待强制关机超时，虚拟机仍在运行".into());
            }
        }
        Some(_) => return Err("虚拟机进程已更换；请重新确认要停止的实例".into()),
        None => {}
    }
    cleanup_vm_runtime(client, cfg, vm, true).await;
    Ok(())
}

async fn wait_for_vm_exit(
    client: &BhyvemgrdClient,
    cfg: &AppConfig,
    vm: &VmSession,
    timeout: Duration,
) -> Result<bool, String> {
    let deadline = tokio::time::Instant::now() + timeout;
    while tokio::time::Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(300)).await;
        if daemon_pid(client, cfg, &vm.vm_id).await?.is_none() {
            return Ok(true);
        }
    }
    Ok(false)
}

pub async fn daemon_pid(
    client: &BhyvemgrdClient,
    cfg: &AppConfig,
    vm_id: &str,
) -> Result<Option<u32>, String> {
    match client.process_get_pid(&vm_pid_pattern(cfg, vm_id)).await {
        Ok(Some(pid)) => Ok(Some(pid)),
        Ok(None) => Ok(check_vm_pid(cfg, vm_id)),
        Err(error) => check_vm_pid(cfg, vm_id)
            .map(Some)
            .ok_or_else(|| error.to_string()),
    }
}

pub(crate) async fn stale_runtime(cfg: &AppConfig, vm: &VmSession) -> bool {
    if Path::new("/dev/vmm").join(&vm.vm_id).exists() {
        return true;
    }
    let expected = format!("{} VM", vm.vm_id);
    for nic in vm
        .network_backends()
        .into_iter()
        .filter(|name| managed_backend(name))
    {
        if interface_description(&nic)
            .await
            .is_some_and(|description| description.trim_matches('"') == expected)
        {
            return true;
        }
    }
    let vm_dir = Path::new(&cfg.vm_path).join(&vm.vm_id);
    vm_dir.join("vtcon").is_dir() || is_socket(vm_dir.join("vnc.sock"))
}

pub async fn cleanup_vm_runtime(
    client: &BhyvemgrdClient,
    cfg: &AppConfig,
    vm: &VmSession,
    full: bool,
) {
    clean_runtime(client, cfg, vm, full, full).await;
}

async fn clean_runtime(
    client: &BhyvemgrdClient,
    cfg: &AppConfig,
    vm: &VmSession,
    remove_taps: bool,
    stop_helpers: bool,
) {
    if check_vm_pid(cfg, &vm.vm_id).is_some() {
        return;
    }
    let vm_dir = Path::new(&cfg.vm_path).join(&vm.vm_id);
    let config = BhyveConfig::load_from_file(&vm_dir.join("bhyve_config.conf"), &vm.vm_id);
    let meta = VmMeta::load_from_file(&vm_dir.join(format!("{}.conf", vm.vm_id)), &vm.vm_id);
    let vm = VmSession {
        bhyve: config.unwrap_or_else(|_| vm.bhyve.clone()),
        meta: meta.unwrap_or_else(|_| vm.meta.clone()),
        ..vm.clone()
    };
    if stop_helpers && !vm.legacy_id() && Path::new("/dev/vmm").join(&vm.vm_id).exists() {
        if let Err(error) = client.vm_destroy(&vm.vm_id).await {
            tracing::warn!(vm = vm.vm_id, %error, "destroy VM device");
        }
    }
    if remove_taps {
        let expected = format!("{} VM", vm.vm_id);
        for nic in vm
            .network_backends()
            .into_iter()
            .filter(|name| managed_backend(name))
        {
            if interface_description(&nic)
                .await
                .is_some_and(|desc| desc.trim_matches('"') == expected)
            {
                let _ = client.network_destroy_device(&nic).await;
            }
        }
    }
    for path in vm_socket_paths(&vm, &vm_dir) {
        if is_socket(&path) {
            let _ = fs::remove_file(path);
        }
    }
    if vm_dir.join("vtcon").is_dir() && !vm.legacy_id() {
        if let Err(error) = client.fs_rmdir(&vm.vm_id, "vtcon", true).await {
            tracing::warn!(vm = vm.vm_id, %error, "remove console directory");
        }
    }
    if stop_helpers && vm.bhyve.get_global("tpm.type") == "swtpm" {
        let path = format!("{}/tpm/swtpm.sock", vm_dir.display());
        let pattern = format!(
            "^{} socket .*[ ,]path={}([ ,]|$)",
            ere_literal(&cfg.swtpm_cmd),
            ere_literal(&path)
        );
        if let Ok(Some(pid)) = client.process_get_pid(&pattern).await {
            let _ = client.process_kill_pid(pid, "-SIGTERM").await;
        }
    }
    if cfg.use_pf && !vm.legacy_id() {
        for (kind, enabled) in pf_flags(&vm) {
            if enabled {
                let _ = client.pf_unload_rules(&vm.vm_id, kind).await;
            }
        }
    }
}

async fn prepare_swtpm(
    client: &BhyvemgrdClient,
    cfg: &AppConfig,
    vm: &VmSession,
) -> Result<(), String> {
    if vm.bhyve.get_global("tpm.type") != "swtpm" {
        return Ok(());
    }
    if check_osreldate() < 1403000 {
        return Err("当前 FreeBSD 版本不支持 swtpm".into());
    }
    let path = vm.bhyve.get_global("tpm.path");
    let expected = Path::new(&cfg.vm_path)
        .join(&vm.vm_id)
        .join("tpm/swtpm.sock");
    if Path::new(&path) != expected {
        return Err(format!("swtpm 路径必须为 {}", expected.display()));
    }
    let dir = Path::new(&path)
        .parent()
        .filter(|dir| dir.is_absolute())
        .ok_or("请输入绝对 TPM socket 路径")?;
    let control = format!("{path}.ctrl");
    if !dir.is_dir() {
        client
            .fs_mkdir(
                &dir.to_string_lossy(),
                &current_username(),
                BHYVEMGRD_GROUP,
                "750",
            )
            .await
            .map_err(|e| e.to_string())?;
    }
    if fs::canonicalize(dir).map_err(|e| e.to_string())? != dir {
        return Err("TPM 目录不能是符号链接".into());
    }
    if !is_socket(&control) {
        run(
            Command::new(&cfg.swtpm_cmd).args([
                "socket",
                "--daemon",
                "--tpmstate",
                &format!("backend-uri=file://{}/swtpm.state", dir.display()),
                "--server",
                &format!("type=unixio,path={path}"),
                "--ctrl",
                &format!("type=unixio,path={control}"),
                "--tpm2",
                "--log",
                &format!("file={}/swtpm.log", dir.display()),
            ]),
            "启动 swtpm",
        )
        .await?;
    }
    run(
        Command::new(&cfg.swtpm_ioctl_cmd).args(["--unix", &control, "-i"]),
        "初始化 swtpm",
    )
    .await
}

fn pf_flags(vm: &VmSession) -> [(&'static str, bool); 4] {
    [
        ("nat", vm.meta.nat),
        ("rdr", vm.meta.pf),
        ("pass-in", vm.meta.pf),
        ("pass-out", vm.meta.pf),
    ]
}

fn vm_socket_paths(vm: &VmSession, vm_dir: &Path) -> Vec<String> {
    vm.bhyve
        .devices
        .iter()
        .filter_map(|dev| {
            let path = match dev {
                BhyveDevice::Display(display) => display.tcp.strip_prefix("unix:")?,
                BhyveDevice::Console(console) => &console.path,
                _ => return None,
            };
            let parent = Path::new(path).parent()?;
            (fs::canonicalize(parent)
                .ok()?
                .starts_with(fs::canonicalize(vm_dir).ok()?)
                && (parent == vm_dir || parent == vm_dir.join("vtcon")))
            .then(|| path.to_owned())
        })
        .collect()
}

fn is_socket(path: impl AsRef<Path>) -> bool {
    fs::symlink_metadata(path).is_ok_and(|metadata| metadata.file_type().is_socket())
}

/// Returns whether an explicit bridge target is already satisfied.
/// Rejects any conflicting membership, leaving existing interfaces untouched.
fn verify_attachment(nic: &NetworkDevice) -> Result<bool, String> {
    if nic.attachment == NetworkAttachment::Auto {
        return Ok(true);
    }
    if !managed_backend(&nic.backend) {
        return Err(format!(
            "显式网络模式需要 tap 或 vmnet 后端：{}",
            nic.backend
        ));
    }
    let bridges = bridge_interfaces_checked()?;
    let target = attachment_target(nic, &bridges)?;
    let mut attached = false;
    for bridge in &bridges {
        if bridge_members(bridge)?.contains(&nic.backend) {
            if target != Some(bridge) {
                return Err(format!("{} 已加入不兼容的网桥 {bridge}", nic.backend));
            }
            attached = true;
        }
    }
    Ok(attached || target.is_none())
}

fn attachment_target<'a>(
    nic: &'a NetworkDevice,
    bridges: &[String],
) -> Result<Option<&'a String>, String> {
    match &nic.attachment {
        NetworkAttachment::Bridged(bridge) => {
            if !bridges.contains(bridge) || !crate::config::pf_rules::valid_interface(bridge) {
                return Err(format!("网桥不存在：{bridge}"));
            }
            Ok(Some(bridge))
        }
        NetworkAttachment::Isolated | NetworkAttachment::Auto => Ok(None),
    }
}

fn validate_explicit_backends(vm: &VmSession) -> Result<(), String> {
    let backends = vm.network_backends();
    for nic in vm.bhyve.devices.iter().filter_map(|device| match device {
        BhyveDevice::Network(nic) => Some(nic),
        _ => None,
    }) {
        if nic.attachment == NetworkAttachment::Auto {
            continue;
        }
        if backends
            .iter()
            .filter(|backend| *backend == &nic.backend)
            .count()
            > 1
        {
            return Err(format!("网卡后端 {} 已被重复使用", nic.backend));
        }
        if !managed_backend(&nic.backend) {
            return Err(format!(
                "显式网络模式需要 tap 或 vmnet 后端：{}",
                nic.backend
            ));
        }
    }
    Ok(())
}

async fn validate_network_attachments(vm: &VmSession) -> Result<(), String> {
    validate_explicit_backends(vm)?;
    for nic in vm.bhyve.devices.iter().filter_map(|device| match device {
        BhyveDevice::Network(nic) if nic.attachment != NetworkAttachment::Auto => Some(nic),
        _ => None,
    }) {
        verify_attachment(nic)?;
        if let Some(description) = interface_description(&nic.backend).await {
            if description.trim_matches('"') != format!("{} VM", vm.vm_id) {
                return Err(format!(
                    "网卡后端 {} 未归属当前虚拟机 {}",
                    nic.backend, vm.vm_id
                ));
            }
        }
    }
    Ok(())
}

async fn interface_description(name: &str) -> Option<String> {
    let output = Command::new("/sbin/ifconfig")
        .arg(name)
        .output()
        .await
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&output.stdout);
    Some(
        text.lines()
            .find_map(|line| line.trim().strip_prefix("description: "))
            .unwrap_or("")
            .to_owned(),
    )
}

async fn run(command: &mut Command, action: &str) -> Result<(), String> {
    let output = tokio::time::timeout(
        Duration::from_secs(120),
        command.kill_on_drop(true).output(),
    )
    .await
    .map_err(|_| format!("{action}: 超时"))?
    .map_err(|e| format!("{action}: {e}"))?;
    if output.status.success() {
        Ok(())
    } else {
        Err(format!(
            "{action}: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ))
    }
}

pub async fn rename_vm(
    client: &BhyvemgrdClient,
    cfg: &AppConfig,
    vm: &VmSession,
    new_raw_name: &str,
) -> Result<(String, String), String> {
    let (new_id, display_name) = normalize_vm_names(new_raw_name)?;
    if daemon_pid(client, cfg, &vm.vm_id).await?.is_some() {
        return Err("请先关闭虚拟机".into());
    }
    let old = Path::new(&cfg.vm_path).join(&vm.vm_id);
    let new = Path::new(&cfg.vm_path).join(&new_id);
    let old_meta = old.join(format!("{}.conf", vm.vm_id));
    let mut meta = VmMeta::load_from_file(&old_meta, &vm.vm_id).map_err(|e| e.to_string())?;
    meta.display_name = display_name.clone();
    if new_id == vm.vm_id {
        meta.save_to_file(&old_meta).map_err(|e| e.to_string())?;
        return Ok((new_id, display_name));
    }
    verify_available_name(client, cfg, &new_id).await?;
    let old_conf = old.join("bhyve_config.conf");
    let original = fs::read_to_string(&old_conf).map_err(|e| e.to_string())?;
    let old_text = old.to_string_lossy();
    let new_text = new.to_string_lossy();
    let new_raw = original
        .lines()
        .map(|line| {
            if line.trim_start().starts_with('#') {
                return line.to_owned();
            }
            let Some((key, value)) = line.split_once('=') else {
                return line.to_owned();
            };
            if key.trim() == "name" {
                return format!("name={new_id}");
            }
            for prefix in ["", "unix:", "/dev/zvol"] {
                if let Some(rest) = value.trim().strip_prefix(&format!("{prefix}{old_text}/")) {
                    return format!("{key}={prefix}{new_text}/{rest}");
                }
            }
            for sep in [".", "-"] {
                if let Some(rest) = value
                    .trim()
                    .strip_prefix(&format!("/dev/nmdm-{}{sep}", vm.vm_id))
                {
                    if matches!(rest.as_bytes(), [b'1'..=b'4', b'A' | b'B']) {
                        return format!("{key}=/dev/nmdm-{new_id}{sep}{rest}");
                    }
                }
            }
            line.to_owned()
        })
        .collect::<Vec<_>>()
        .join("\n")
        + "\n";
    let zfs = crate::sys::zfs::is_vm_dataset(&old)?;
    move_vm_dir(client, cfg, &old, &new, zfs).await?;
    let moved_meta = new.join(format!("{}.conf", vm.vm_id));
    let new_meta = new.join(format!("{new_id}.conf"));
    let new_conf = new.join("bhyve_config.conf");
    let result = async {
        fs::copy(&moved_meta, &new_meta).map_err(|e| e.to_string())?;
        meta.name = new_id.clone();
        meta.config_path = new_conf.to_string_lossy().into_owned();
        meta.save_to_file(&new_meta).map_err(|e| e.to_string())?;
        atomic_write(&new_conf, &new_raw).map_err(|e| e.to_string())?;
        if client.is_registered(&vm.vm_id).await {
            match client.vm_rename(&vm.vm_id, &new_id).await {
                Ok(()) => {}
                Err(IpcError::Unsupported(_)) => {
                    client.vm_create(&new_id).await.map_err(|e| e.to_string())?;
                    if let Err(error) = client.vm_delete(&vm.vm_id).await {
                        let _ = client.vm_delete(&new_id).await;
                        return Err(error.to_string());
                    }
                }
                Err(error) => return Err(error.to_string()),
            }
        } else {
            client.vm_create(&new_id).await.map_err(|e| e.to_string())?;
        }
        Ok(())
    }
    .await;
    if let Err(error) = result {
        let restore = atomic_write(&new_conf, &original);
        let _ = fs::remove_file(&new_meta);
        let moved_back = move_vm_dir(client, cfg, &new, &old, zfs).await;
        return match (restore, moved_back) {
            (Ok(()), Ok(())) => Err(error),
            (config, dir) => Err(format!("{error}；还原失败: {config:?}, {dir:?}")),
        };
    }
    fs::remove_file(moved_meta).map_err(|e| format!("已重命名；清理旧元数据失败: {e}"))?;
    if let Err(error) = super::dnsmasq::rename_records(client, &vm.vm_id, &new_id).await {
        tracing::warn!(vm = new_id, %error, "rename dnsmasq records");
    }
    Ok((new_id, display_name))
}

async fn move_vm_dir(
    client: &BhyvemgrdClient,
    cfg: &AppConfig,
    old: &Path,
    new: &Path,
    zfs: bool,
) -> Result<(), String> {
    let old_id = old
        .file_name()
        .and_then(|part| part.to_str())
        .ok_or("旧目录名称无效")?;
    let new_id = new
        .file_name()
        .and_then(|part| part.to_str())
        .ok_or("新目录名称无效")?;
    match if zfs {
        client.zfs_rename_dataset(old_id, new_id).await
    } else {
        client.fs_mvdir(old_id, new_id).await
    } {
        Ok(()) => return Ok(()),
        Err(IpcError::Unsupported(_)) => {}
        Err(error) => return Err(error.to_string()),
    }
    if !zfs {
        return fs::rename(old, new).map_err(|e| e.to_string());
    }
    let old_dataset = old.to_string_lossy();
    let new_dataset = new.to_string_lossy();
    let args = [
        "rename",
        old_dataset.trim_start_matches('/'),
        new_dataset.trim_start_matches('/'),
    ];
    if run(Command::new("/sbin/zfs").args(args), "重命名 ZFS 数据集")
        .await
        .is_err()
    {
        let elev = if cfg.use_sudo {
            "/usr/local/bin/sudo"
        } else {
            "/usr/local/bin/doas"
        };
        run(
            Command::new(elev).args(["-n", "/sbin/zfs"]).args(args),
            "重命名 ZFS 数据集",
        )
        .await?;
    }
    Ok(())
}

pub async fn delete_vm(
    client: &BhyvemgrdClient,
    cfg: &AppConfig,
    vm_id: &str,
) -> Result<(), String> {
    delete_vm_with_force(client, cfg, vm_id, false).await
}

pub async fn delete_vm_with_force(
    client: &BhyvemgrdClient,
    cfg: &AppConfig,
    vm_id: &str,
    force: bool,
) -> Result<(), String> {
    if !daemon_safe_id(vm_id) {
        return Err("请先重命名旧式 ID".into());
    }
    if daemon_pid(client, cfg, vm_id).await?.is_some() {
        return Err("请先关闭虚拟机".into());
    }
    let vm_dir = Path::new(&cfg.vm_path).join(vm_id);
    if crate::sys::zfs::is_vm_dataset(&vm_dir)? {
        client
            .zfs_destroy_with_force(vm_id, "vm", "", true, force)
            .await
            .map_err(|e| e.to_string())?;
    } else {
        client
            .fs_rmdir(vm_id, "vm", true)
            .await
            .map_err(|e| e.to_string())?;
    }
    if let Err(error) = super::dnsmasq::remove_records(client, vm_id).await {
        tracing::warn!(vm = vm_id, %error, "remove dnsmasq records");
    }
    client
        .vm_delete(vm_id)
        .await
        .map_err(|e| format!("存储已删除，更新守护进程清单失败: {e}"))?;
    Ok(())
}

async fn verify_available_name(
    client: &BhyvemgrdClient,
    cfg: &AppConfig,
    vm_id: &str,
) -> Result<(), String> {
    let disk_has = |id: &str| {
        fs::symlink_metadata(Path::new(&cfg.vm_path).join(id)).is_ok()
            || fs::symlink_metadata(Path::new("/dev/vmm").join(id)).is_ok()
    };
    if !disk_has(vm_id) && !client.is_registered(vm_id).await {
        return Ok(());
    }
    let registered = client.registered_names().await;
    let suggestion = suggest_id(vm_id, |name| disk_has(name) || registered.contains(name));
    Err(format!("底层标识 {vm_id} 已存在；可使用 {suggestion}"))
}

/// Materialize new raw disks named by the device editor. Existing disks are only attached.
pub async fn save_hardware(
    client: &BhyvemgrdClient,
    cfg: &AppConfig,
    vm: &VmSession,
) -> Result<(), String> {
    if daemon_pid(client, cfg, &vm.vm_id).await?.is_some() {
        return Err("请先关闭虚拟机".into());
    }
    validate_network_attachments(vm).await?;
    let dir = Path::new(&cfg.vm_path).join(&vm.vm_id);
    let path = dir.join("bhyve_config.conf");
    let old = BhyveConfig::load_from_file(&path, &vm.vm_id).map_err(|e| e.to_string())?;
    let mut created = Vec::new();
    let result = (|| {
        for disk in vm.bhyve.devices.iter().filter_map(|dev| match dev {
            BhyveDevice::Storage(disk) => Some(disk),
            _ => None,
        }) {
            if old.devices.iter().any(
                |dev| matches!(dev, BhyveDevice::Storage(previous) if previous.path == disk.path),
            ) {
                continue;
            }
            let disk_path = Path::new(&disk.path);
            if disk_path.is_absolute() && disk_path.exists() {
                continue;
            }
            if disk.controller == StorageController::Nvme && disk.ram_mb > 0 && disk.path.is_empty()
            {
                continue;
            }
            let name = disk_path
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or_default();
            let managed = name
                .strip_prefix("disk")
                .and_then(|rest| rest.strip_suffix(".img"))
                .is_some_and(|n| !n.is_empty() && n.bytes().all(|byte| byte.is_ascii_digit()));
            if disk.controller == StorageController::AhciCd
                || disk_path.parent() != Some(dir.as_path())
                || !managed
            {
                return Err(format!("磁盘或安装介质不存在：{}", disk.path));
            }
            if fs::canonicalize(&dir).map_err(|e| e.to_string())? != dir {
                return Err("虚拟机目录不能是符号链接".into());
            }
            let size = disk
                .size_gb
                .checked_mul(1 << 30)
                .filter(|&size| size > 0 && size <= i64::MAX as u64)
                .ok_or("请输入有效的磁盘容量（GiB）")?;
            let file = fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .custom_flags(libc::O_NOFOLLOW)
                .open(disk_path)
                .map_err(|e| e.to_string())?;
            created.push(disk_path);
            file.set_len(size).map_err(|e| e.to_string())?;
        }
        vm.bhyve.save_to_file(&path).map_err(|e| e.to_string())
    })();
    if result.is_err() {
        for path in created {
            if let Err(error) = fs::remove_file(path) {
                tracing::warn!(%error, "remove new disk after failed save");
            }
        }
    }
    result
}

pub async fn create_vm(
    client: &BhyvemgrdClient,
    cfg: &AppConfig,
    vm: &mut VmSession,
    raw_image: Option<&Path>,
    cloud_init: Option<CloudInitSource>,
) -> Result<(), String> {
    let vm_dir = Path::new(&cfg.vm_path).join(&vm.vm_id);
    let dir = vm_dir.to_str().ok_or("虚拟机路径必须为有效 UTF-8")?;
    if !daemon_safe_id(&vm.vm_id)
        || vm.vm_id.len() > 63
        || !crate::config::app_conf::valid_vm_root(&cfg.vm_path)
    {
        return Err("虚拟机目录或 ID 无效".into());
    }
    verify_available_name(client, cfg, &vm.vm_id).await?;
    validate_network_attachments(vm).await?;
    if !Path::new(crate::sys::freebsd::firmware_path()).is_file() {
        return Err("缺少虚拟机固件".into());
    }
    let user = current_username();
    if cfg.use_zfs {
        if !Path::new(&cfg.vm_path).is_dir() {
            client
                .zfs_create_dataset("root", "", &cfg.zfs_create_options, true)
                .await
                .map_err(|e| e.to_string())?;
        }
        client
            .zfs_create_dataset("vm", &vm.vm_id, &cfg.zfs_create_options, false)
            .await
            .map_err(|e| e.to_string())?;
    } else {
        client
            .fs_mkdir(dir, &user, BHYVEMGRD_GROUP, "750")
            .await
            .map_err(|e| e.to_string())?;
    }
    let mut records_written = false;
    let result = async {
        if cfg.use_zfs {
            client
                .fs_chown(dir, &user, BHYVEMGRD_GROUP)
                .await
                .map_err(|e| e.to_string())?;
        }
        client
            .fs_chmod(dir, "750")
            .await
            .map_err(|e| e.to_string())?;
        let mut bootvars = vm.bhyve.get_global("bootvars");
        if bootvars.is_empty() {
            bootvars = vm
                .bhyve
                .extra_raw
                .get("lpc.bootvars")
                .cloned()
                .unwrap_or_default();
        }
        if !bootvars.is_empty() {
            let mut file = fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .custom_flags(libc::O_NOFOLLOW)
                .open(&bootvars)
                .map_err(|e| e.to_string())?;
            std::io::copy(
                &mut fs::File::open(UEFI_VARS).map_err(|e| e.to_string())?,
                &mut file,
            )
            .map_err(|e| format!("复制 UEFI 变量模板失败: {e}"))?;
        }
        for disk in vm.bhyve.devices.iter().filter_map(|device| match device {
            BhyveDevice::Storage(disk) if disk.controller != StorageController::AhciCd => {
                Some(disk)
            }
            _ => None,
        }) {
            if matches!(
                disk.backend_type,
                StorageBackendType::ZfsSparseVolume | StorageBackendType::ZfsVolume
            ) {
                client
                    .zfs_create_zvol(
                        &vm.vm_id,
                        "disk0",
                        disk.size_gb,
                        disk.backend_type == StorageBackendType::ZfsSparseVolume,
                    )
                    .await
                    .map_err(|e| e.to_string())?;
            } else {
                let size = disk
                    .size_gb
                    .checked_mul(1 << 30)
                    .ok_or("磁盘容量超出范围")?;
                if let Some(source) = raw_image {
                    let original_size = fs::metadata(source)
                        .map_err(|e| format!("读取源镜像失败: {e}"))?
                        .len();
                    if original_size > size {
                        return Err("配置的磁盘容量小于源镜像".into());
                    }
                    run(
                        Command::new("/bin/cp").arg(source).arg(&disk.path),
                        "复制源镜像",
                    )
                    .await?;
                }
                fs::OpenOptions::new()
                    .write(true)
                    .create(true)
                    .truncate(false)
                    .mode(0o600)
                    .custom_flags(libc::O_NOFOLLOW)
                    .open(&disk.path)
                    .and_then(|file| file.set_len(size))
                    .map_err(|e| format!("创建或扩展磁盘失败: {e}"))?;
            }
        }
        if let Some(seed) = &cloud_init {
            provision_seed(&vm_dir, seed)?;
        }
        vm.bhyve
            .save_to_file(&vm_dir.join("bhyve_config.conf"))
            .map_err(|e| e.to_string())?;
        if cfg.use_dnsmasq {
            let static_ipv4 = !vm.meta.ipaddress.is_empty();
            super::dnsmasq::assign_records(client, cfg, vm, static_ipv4).await?;
            records_written = true;
        }
        vm.meta
            .save_to_file(&vm_dir.join(format!("{}.conf", vm.vm_id)))
            .map_err(|e| e.to_string())?;
        client
            .vm_create(&vm.vm_id)
            .await
            .map_err(|e| e.to_string())?;
        Ok(())
    }
    .await;
    if let Err(error) = result {
        if records_written {
            if let Err(error) = super::dnsmasq::remove_records(client, &vm.vm_id).await {
                tracing::warn!(vm = vm.vm_id, %error, "remove dnsmasq records after failed creation");
            }
        }
        let rollback = if cfg.use_zfs {
            client
                .zfs_destroy(&vm.vm_id, "vm", "", true)
                .await
                .map_err(|e| e.to_string())
        } else {
            client
                .fs_rmdir(&vm.vm_id, "vm", true)
                .await
                .map_err(|e| e.to_string())
        };
        return Err(match rollback {
            Ok(()) => error,
            Err(e) => format!("{error}；清理未完成: {e}"),
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::device::{NetworkModel, PciSlot};

    fn nic(slot: u8, backend: &str, attachment: NetworkAttachment) -> BhyveDevice {
        BhyveDevice::Network(NetworkDevice {
            pci: PciSlot::new(0, slot, 0),
            model: NetworkModel::VirtioNet,
            backend: backend.into(),
            attachment,
            mac: String::new(),
            mtu: 1500,
        })
    }

    #[test]
    fn custom_backend_is_valid_only_in_auto_mode() {
        let mut vm = VmSession::orphan("test".into());
        vm.bhyve.devices = vec![nic(10, "netmap:em0", NetworkAttachment::Auto)];
        assert!(validate_explicit_backends(&vm).is_ok());
        for mode in [
            NetworkAttachment::Isolated,
            NetworkAttachment::Bridged("bhyve0".into()),
        ] {
            vm.bhyve.devices = vec![nic(10, "netmap:em0", mode)];
            assert!(
                validate_explicit_backends(&vm)
                    .unwrap_err()
                    .contains("tap 或 vmnet")
            );
        }
    }

    #[test]
    fn explicit_nic_cannot_share_an_auto_backend() {
        let mut vm = VmSession::orphan("test".into());
        vm.bhyve.devices = vec![
            nic(10, "tap10", NetworkAttachment::Auto),
            nic(11, "tap10", NetworkAttachment::Isolated),
        ];
        assert!(
            validate_explicit_backends(&vm)
                .unwrap_err()
                .contains("重复使用")
        );
        vm.bhyve.devices[1] = nic(11, "tap11", NetworkAttachment::Isolated);
        assert!(validate_explicit_backends(&vm).is_ok());
    }

    #[test]
    fn missing_bridge_cannot_be_selected() {
        let BhyveDevice::Network(network) =
            nic(10, "tap10", NetworkAttachment::Bridged("bhyve0".into()))
        else {
            unreachable!();
        };
        assert!(
            attachment_target(&network, &["bridge1".into()])
                .unwrap_err()
                .contains("网桥不存在")
        );
        assert_eq!(
            attachment_target(&network, &["bhyve0".into()])
                .unwrap()
                .map(String::as_str),
            Some("bhyve0")
        );
    }
}
