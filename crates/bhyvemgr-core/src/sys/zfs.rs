use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::Path;
use std::process::Command;

use crate::model::vm::ZfsSnapshotItem;

pub fn list_zpools() -> Vec<String> {
    Command::new("/sbin/zpool")
        .args(["list", "-H", "-o", "name"])
        .output()
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .map(|s| {
            s.lines()
                .map(|l| l.trim().to_string())
                .filter(|l| !l.is_empty())
                .collect()
        })
        .unwrap_or_default()
}

pub(crate) fn is_vm_dataset(path: &Path) -> Result<bool, String> {
    let parent = path.parent().ok_or("虚拟机目录无上级路径")?;
    let info = fs::symlink_metadata(path).map_err(|e| e.to_string())?;
    if !info.is_dir() {
        return Err("虚拟机路径不是实际目录".into());
    }
    let text = path.to_str().ok_or("虚拟机路径必须为有效 UTF-8")?;
    let dataset = text.trim_start_matches('/');
    if Command::new("/sbin/zfs")
        .args(["list", "-H", "-o", "mountpoint", dataset])
        .output()
        .is_ok_and(|o| o.status.success() && String::from_utf8_lossy(&o.stdout).trim() == text)
    {
        return Ok(true);
    }
    if info.dev() != fs::metadata(parent).map_err(|e| e.to_string())?.dev() {
        return Err("虚拟机目录使用独立挂载点，但数据集路径与 bhyvemgrd 的配置不匹配".into());
    }
    Ok(false)
}

pub fn vm_dataset(vm_path: &str, vm_id: &str) -> Option<String> {
    let path = Path::new(vm_path).join(vm_id);
    let output = Command::new("/sbin/zfs")
        .args(["list", "-H", "-t", "filesystem", "-o", "name,mountpoint"])
        .arg(&path)
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let line = std::str::from_utf8(&output.stdout).ok()?.lines().next()?;
    let (dataset, mountpoint) = line.split_once('\t')?;
    (Path::new(mountpoint) == path).then(|| dataset.to_owned())
}

pub fn list_vm_snapshots(vm_path: &str, vm_id: &str) -> Vec<ZfsSnapshotItem> {
    vm_dataset(vm_path, vm_id)
        .as_deref()
        .map(list_snapshots)
        .unwrap_or_default()
}

pub fn list_snapshots(dataset: &str) -> Vec<ZfsSnapshotItem> {
    Command::new("/sbin/zfs")
        .args([
            "list",
            "-H",
            "-p",
            "-t",
            "snapshot",
            "-o",
            "name,creation,used,referenced",
            "-s",
            "creation",
            "-r",
            dataset,
        ])
        .output()
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .map(|s| {
            s.lines()
                .filter_map(|line| {
                    let cols: Vec<&str> = line.split('\t').collect();
                    if cols.len() >= 4
                        && cols[0]
                            .split_once('@')
                            .is_some_and(|(parent, _)| parent == dataset)
                    {
                        Some(ZfsSnapshotItem {
                            full_name: cols[0].trim().to_string(),
                            creation: format_creation(cols[1]),
                            used: size_label(cols[2]),
                            referenced: size_label(cols[3]),
                        })
                    } else {
                        None
                    }
                })
                .collect()
        })
        .unwrap_or_default()
}

fn size_label(bytes: &str) -> String {
    let Ok(bytes) = bytes.parse::<u64>() else {
        return bytes.into();
    };
    for (scale, unit) in [(1 << 30, "GiB"), (1 << 20, "MiB"), (1 << 10, "KiB")] {
        if bytes >= scale {
            return format!("{:.1} {unit}", bytes as f64 / scale as f64);
        }
    }
    format!("{bytes} B")
}

fn format_creation(epoch: &str) -> String {
    let Ok(epoch) = epoch.parse::<libc::time_t>() else {
        return epoch.into();
    };
    let mut time = std::mem::MaybeUninit::<libc::tm>::uninit();
    let mut output = [0u8; 32];
    let len = unsafe {
        if libc::localtime_r(&epoch, time.as_mut_ptr()).is_null() {
            0
        } else {
            libc::strftime(
                output.as_mut_ptr().cast(),
                output.len(),
                c"%Y-%m-%d %H:%M:%S".as_ptr(),
                time.as_ptr(),
            )
        }
    };
    String::from_utf8_lossy(&output[..len]).into_owned()
}
