use std::fs;
use std::path::Path;
use std::process::Command;

use crate::config::app_conf::AppConfig;
use crate::config::bhyve_conf::BhyveConfig;
use crate::config::pf_rules::VmPfRules;
use crate::config::vm_meta::VmMeta;
use crate::model::vm::{VmSession, VmState, valid_disk_id};
use crate::sys::zfs::{list_snapshots, vm_dataset};

pub fn check_kernel_modules() -> Vec<&'static str> {
    let mut missing = Vec::new();
    for m in ["vmm", "nmdm", "mac_do"] {
        let ok = Command::new("/sbin/kldstat")
            .args(["-q", "-m", m])
            .status()
            .is_ok_and(|s| s.success());
        if !ok {
            missing.push(m);
        }
    }
    missing
}

pub fn check_osreldate() -> u64 {
    sysctl_number(c"kern.osreldate", 4)
}

pub fn host_limits() -> (u32, u64) {
    (
        sysctl_number(c"hw.ncpu", 4) as u32,
        sysctl_number(c"hw.physmem", 8),
    )
}

#[cfg(target_os = "freebsd")]
fn sysctl_number(name: &std::ffi::CStr, bytes: usize) -> u64 {
    let mut value = [0u8; 8];
    let mut len = bytes;
    let status = unsafe {
        libc::sysctlbyname(
            name.as_ptr(),
            value.as_mut_ptr().cast(),
            &mut len,
            std::ptr::null(),
            0,
        )
    };
    if status != 0 {
        return 0;
    }
    match len {
        4 => u64::from(u32::from_ne_bytes(
            value[..4].try_into().expect("four bytes"),
        )),
        8 => u64::from_ne_bytes(value),
        _ => 0,
    }
}

#[cfg(not(target_os = "freebsd"))]
fn sysctl_number(_: &std::ffi::CStr, _: usize) -> u64 {
    0
}

pub const UEFI_ROM: &str = "/usr/local/share/uefi-firmware/BHYVE_UEFI.fd";
pub const UEFI_VARS: &str = "/usr/local/share/uefi-firmware/BHYVE_UEFI_VARS.fd";
pub const UBOOT_ROM: &str = "/usr/local/share/u-boot/u-boot-bhyve-arm64/u-boot.bin";

pub fn firmware_path() -> &'static str {
    if cfg!(target_arch = "aarch64") {
        UBOOT_ROM
    } else {
        UEFI_ROM
    }
}

pub fn executable(path: &str) -> bool {
    use std::os::unix::fs::PermissionsExt;
    fs::metadata(path).is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
}

pub fn in_bhyvemgrd_group() -> bool {
    let mut group = std::mem::MaybeUninit::<libc::group>::uninit();
    let mut result = std::ptr::null_mut();
    let mut buffer = [0u8; 4096];
    unsafe {
        if libc::getgrnam_r(
            c"bhyvemgrd".as_ptr(),
            group.as_mut_ptr(),
            buffer.as_mut_ptr().cast(),
            buffer.len(),
            &mut result,
        ) != 0
            || result.is_null()
        {
            return false;
        }
        let gid = (*result).gr_gid;
        if libc::getegid() == gid {
            return true;
        }
        let count = libc::getgroups(0, std::ptr::null_mut());
        if count <= 0 {
            return false;
        }
        let mut groups = vec![0; count as usize];
        let read = libc::getgroups(count, groups.as_mut_ptr());
        read > 0 && groups[..read as usize].contains(&gid)
    }
}

pub fn interfaces() -> Vec<(String, Option<std::net::IpAddr>)> {
    let mut head = std::ptr::null_mut();
    if unsafe { libc::getifaddrs(&mut head) } != 0 {
        return Vec::new();
    }
    let mut entries = Vec::new();
    let mut cursor = head;
    while !cursor.is_null() {
        let item = unsafe { &*cursor };
        if !item.ifa_name.is_null() {
            let name = unsafe { std::ffi::CStr::from_ptr(item.ifa_name) }
                .to_string_lossy()
                .into_owned();
            let addr = if item.ifa_addr.is_null() {
                None
            } else {
                match i32::from(unsafe { (*item.ifa_addr).sa_family }) {
                    libc::AF_INET => {
                        let addr = unsafe { &*item.ifa_addr.cast::<libc::sockaddr_in>() };
                        Some(std::net::Ipv4Addr::from(addr.sin_addr.s_addr.to_ne_bytes()).into())
                    }
                    libc::AF_INET6 => {
                        let addr = unsafe { &*item.ifa_addr.cast::<libc::sockaddr_in6>() };
                        Some(std::net::Ipv6Addr::from(addr.sin6_addr.s6_addr).into())
                    }
                    _ => None,
                }
            };
            entries.push((name, addr));
        }
        cursor = item.ifa_next;
    }
    unsafe {
        libc::freeifaddrs(head);
    }
    entries
}

pub fn bridge_interfaces() -> Vec<String> {
    bridge_interfaces_checked().unwrap_or_default()
}

pub(crate) fn bridge_interfaces_checked() -> Result<Vec<String>, String> {
    let output = Command::new("/sbin/ifconfig")
        .args(["-g", "bridge"])
        .output()
        .map_err(|err| err.to_string())?;
    if !output.status.success() {
        return Err(format!(
            "无法查询网桥：{}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    Ok(String::from_utf8_lossy(&output.stdout)
        .split_whitespace()
        .map(str::to_owned)
        .collect())
}

pub fn bridge_members(bridge: &str) -> Result<Vec<String>, String> {
    if !crate::config::pf_rules::valid_interface(bridge)
        || !bridge_interfaces_checked()?
            .iter()
            .any(|name| name == bridge)
    {
        return Err(format!("网桥不存在：{bridge}"));
    }
    let output = Command::new("/sbin/ifconfig")
        .arg(bridge)
        .output()
        .map_err(|err| err.to_string())?;
    if !output.status.success() {
        return Err(format!(
            "无法查询网桥 {bridge}：{}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    Ok(String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter_map(|line| line.trim().strip_prefix("member: "))
        .filter_map(|line| line.split_whitespace().next())
        .map(str::to_owned)
        .collect())
}

pub fn listening_tcp_ports() -> std::collections::HashSet<u16> {
    Command::new("/usr/bin/sockstat")
        .args(["-4", "-6", "-l", "-P", "tcp"])
        .output()
        .ok()
        .map(|out| {
            String::from_utf8_lossy(&out.stdout)
                .lines()
                .skip(1)
                .filter_map(|line| line.split_ascii_whitespace().nth(5))
                .filter_map(tcp_port)
                .collect()
        })
        .unwrap_or_default()
}

pub fn tcp_port(endpoint: &str) -> Option<u16> {
    if endpoint.starts_with("unix:") {
        return None;
    }
    endpoint.rsplit(':').next()?.parse().ok()
}

pub fn free_port(first: u16, used: &std::collections::HashSet<u16>) -> Option<u16> {
    (first..=u16::MAX).find(|port| !used.contains(port))
}

pub fn current_username() -> String {
    std::env::var("USER").unwrap_or_else(|_| "root".into())
}

pub fn check_vm_pid(cfg: &AppConfig, vm_id: &str) -> Option<u32> {
    let pattern = vm_pid_pattern(cfg, vm_id);
    Command::new("/usr/bin/pgrep")
        .args(["-f", &pattern])
        .output()
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .and_then(|s| s.lines().next().and_then(|l| l.trim().parse::<u32>().ok()))
}

pub fn vm_pid_pattern(cfg: &AppConfig, vm_id: &str) -> String {
    let path = format!(
        "{}/{vm_id}/bhyve_config.conf",
        cfg.vm_path.trim_end_matches('/')
    );
    format!(
        "^bhyve: {}$|^{} -k {}($| )",
        ere_literal(vm_id),
        ere_literal(&cfg.bhyve_cmd),
        ere_literal(&path)
    )
}

pub(crate) fn ere_literal(s: &str) -> String {
    let mut escaped = String::new();
    for c in s.chars() {
        if r"\.^$|?*+()[]{}".contains(c) {
            escaped.push('\\');
        }
        escaped.push(c);
    }
    escaped
}

pub fn load_all_vms(cfg: &AppConfig) -> Vec<VmSession> {
    let mut out = Vec::new();
    let root = Path::new(&cfg.vm_path);
    let Ok(entries) = fs::read_dir(root) else {
        return out;
    };
    for entry in entries.flatten() {
        let dir = entry.path();
        if !dir.is_dir() {
            continue;
        }
        let Some(vm_id) = dir
            .file_name()
            .and_then(|n| n.to_str())
            .map(|s| s.to_string())
        else {
            continue;
        };
        if !entry.file_type().is_ok_and(|ty| ty.is_dir()) || !valid_disk_id(&vm_id) {
            continue;
        }
        let bhyve_path = dir.join("bhyve_config.conf");
        let meta_path = dir.join(format!("{vm_id}.conf"));
        if !bhyve_path.exists() && !meta_path.exists() {
            continue;
        }
        let meta = VmMeta::load_from_file(&meta_path, &vm_id);
        let bhyve = BhyveConfig::load_from_file(&bhyve_path, &vm_id);
        let load_error = meta
            .as_ref()
            .err()
            .map(|e| format!("{}: {e}", meta_path.display()))
            .or_else(|| {
                bhyve
                    .as_ref()
                    .err()
                    .map(|e| format!("{}: {e}", bhyve_path.display()))
            });
        let meta = meta.unwrap_or_default();
        let bhyve = bhyve.unwrap_or_else(|_| BhyveConfig::new_empty(&vm_id));
        let pid = check_vm_pid(cfg, &vm_id);
        let state = if pid.is_some() {
            VmState::Running
        } else {
            VmState::Stopped
        };
        let dataset = if cfg.use_zfs {
            vm_dataset(&cfg.vm_path, &vm_id)
        } else {
            None
        };
        let snapshots = dataset.as_deref().map(list_snapshots).unwrap_or_default();
        out.push(VmSession {
            vm_id,
            meta,
            bhyve,
            pf_rules: VmPfRules::load(&dir),
            dataset,
            snapshots,
            state,
            pid,
            load_error,
        });
    }
    out.sort_by(|a, b| a.display_name().cmp(&b.display_name()));
    out
}

pub fn generate_bhyve_mac() -> String {
    let id = uuid::Uuid::new_v4();
    let b = id.as_bytes();
    format!("58:9c:fc:0{:x}:{:02x}:{:02x}", b[0] & 0x0f, b[1], b[2])
}
