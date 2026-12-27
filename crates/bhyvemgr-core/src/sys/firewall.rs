use std::fs;
use std::net::Ipv4Addr;
use std::path::Path;

use super::lifecycle::daemon_pid;
use crate::config::app_conf::{AppConfig, atomic_write};
use crate::config::pf_rules::{RULE_KINDS, valid_interface};
use crate::config::vm_meta::VmMeta;
use crate::ipc::client::BhyvemgrdClient;
use crate::model::vm::VmSession;

pub async fn save(
    client: &BhyvemgrdClient,
    cfg: &AppConfig,
    vm: &VmSession,
    apply: bool,
) -> Result<(), String> {
    if vm.legacy_id() || !cfg.use_pf || vm.meta.ipaddress.parse::<Ipv4Addr>().is_err() {
        return Err("PF 需要有效的 VM ID 和 IPv4 地址".into());
    }
    let external = vm.pf_rules.external(&cfg.external_interface);
    if (vm.meta.nat || !vm.pf_rules.redirect.is_empty()) && !valid_interface(external) {
        return Err("请设置有效的 PF 外网接口".into());
    }
    let path = Path::new(&cfg.vm_path).join(&vm.vm_id);
    let pf = path.join("pf");
    if pf.symlink_metadata().is_ok_and(|meta| !meta.is_dir()) {
        return Err("PF 目录不能是符号链接".into());
    }
    let config = path.join(format!("{}.conf", vm.vm_id));
    let mut meta = VmMeta::load_from_file(&config, &vm.vm_id).map_err(|e| e.to_string())?;
    let apply = apply && daemon_pid(client, cfg, &vm.vm_id).await?.is_some();
    let old_enabled = [meta.nat, meta.pf, meta.pf, meta.pf];
    let new_enabled = [vm.meta.nat, vm.meta.pf, vm.meta.pf, vm.meta.pf];
    let mut files = Vec::new();
    for kind in RULE_KINDS {
        let file = pf.join(format!("{kind}.rules"));
        match file.symlink_metadata() {
            Ok(info) if info.is_file() => files.push((
                file.clone(),
                Some(fs::read_to_string(file).map_err(|e| e.to_string())?),
            )),
            Ok(_) => return Err("PF 配置目标不是常规文件".into()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => files.push((file, None)),
            Err(e) => return Err(e.to_string()),
        }
    }
    let result = async {
        if apply {
            for (index, kind) in RULE_KINDS.iter().enumerate() {
                if files[index].1.is_some() {
                    client
                        .pf_unload_rules(&vm.vm_id, kind)
                        .await
                        .map_err(|e| e.to_string())?;
                }
            }
        }
        vm.pf_rules
            .save_all(
                &path,
                external,
                &vm.meta.ipaddress,
                &vm.meta.ip6address,
                vm.meta.nat,
                true,
            )
            .map_err(|e| e.to_string())?;
        if apply {
            for (index, kind) in RULE_KINDS.iter().enumerate() {
                if new_enabled[index] && files[index].0.is_file() {
                    client
                        .pf_load_rules(&vm.vm_id, kind)
                        .await
                        .map_err(|e| e.to_string())?;
                }
            }
        }
        meta.nat = vm.meta.nat;
        meta.pf = vm.meta.pf;
        meta.save_to_file(&config).map_err(|e| e.to_string())
    }
    .await;
    if result.is_err() {
        for (index, (file, old)) in files.into_iter().enumerate() {
            let kind = RULE_KINDS[index];
            if apply && file.is_file() {
                let _ = client.pf_unload_rules(&vm.vm_id, kind).await;
            }
            if let Some(old) = old {
                if let Err(error) = atomic_write(&file, &old) {
                    tracing::warn!(%error, "restore PF file");
                    continue;
                }
                if apply && old_enabled[index] {
                    let _ = client.pf_load_rules(&vm.vm_id, kind).await;
                }
            } else if file.is_file() {
                let _ = fs::remove_file(file);
            }
        }
    }
    result
}
