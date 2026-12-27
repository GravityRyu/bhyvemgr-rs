use std::fs;
use std::io;
use std::net::Ipv4Addr;
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;
use tokio::process::Command as AsyncCommand;

#[derive(Debug, Clone)]
pub struct CloudInitParams {
    pub hostname: String,
    pub instance_id: String,
    pub username: String,
    pub ssh_pubkey: String,
    pub mac: String,
    pub use_sudo: bool,
    pub use_doas: bool,
    pub static_ipv4: Option<(String, String, String)>, // (cidr, gw, dns)
    pub static_ipv6: Option<(String, String, String)>, // (cidr, gw, dns)
}

#[derive(Debug, Clone)]
pub enum CloudInitSource {
    Minimal(CloudInitParams),
    Files(PathBuf),
}

pub fn provision_seed(vm_dir: &Path, cloud_init: &CloudInitSource) -> Result<(), String> {
    let target = vm_dir.join("cloud-data");
    fs::DirBuilder::new()
        .mode(0o750)
        .create(&target)
        .map_err(|e| e.to_string())?;
    match cloud_init {
        CloudInitSource::Minimal(params) => {
            generate_minimal_cloud_init(&target, params).map_err(|e| e.to_string())?
        }
        CloudInitSource::Files(source) => {
            for name in ["meta-data", "user-data", "network-config"] {
                let path = source.join(name);
                if !path.is_file() {
                    return Err(format!("找不到 Cloud-Init 文件：{}", path.display()));
                }
                let output = target.join(name);
                fs::copy(&path, &output).map_err(|e| e.to_string())?;
                fs::set_permissions(output, fs::Permissions::from_mode(0o640))
                    .map_err(|e| e.to_string())?;
            }
        }
    }
    build_cidata_iso(&target, &vm_dir.join("seed.iso"))
}

pub fn valid_ssh_public_key(value: &str) -> bool {
    if value.is_empty() {
        return true;
    }
    if value.contains(['\r', '\n']) {
        return false;
    }
    let mut fields = value.split_ascii_whitespace();
    fields
        .next()
        .is_some_and(|name| name.starts_with("ssh-") || name.starts_with("ecdsa-"))
        && fields.next().is_some_and(|base| {
            base.len() > 16
                && base
                    .bytes()
                    .all(|ch| ch.is_ascii_alphanumeric() || b"+/=".contains(&ch))
        })
}

pub fn generate_minimal_cloud_init(
    dest_dir: &Path,
    p: &CloudInitParams,
) -> Result<(), std::io::Error> {
    if p.username.is_empty()
        || !p.username.as_bytes()[0].is_ascii_lowercase()
        || !p
            .username
            .bytes()
            .all(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit() || matches!(ch, b'_' | b'-'))
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Cloud-Init 用户名须以小写英文字母开头",
        ));
    }
    if let Some((address, gateway, dns)) = &p.static_ipv4 {
        if address.parse::<ipnet::Ipv4Net>().is_err()
            || [gateway, dns]
                .into_iter()
                .any(|value| !value.is_empty() && value.parse::<Ipv4Addr>().is_err())
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Cloud-Init 静态 IPv4、网关或 DNS 格式无效",
            ));
        }
    }
    if !valid_ssh_public_key(&p.ssh_pubkey) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "SSH 公钥格式不正确",
        ));
    }
    if let Some((address, gateway, dns)) = &p.static_ipv6 {
        if address.parse::<ipnet::Ipv6Net>().is_err()
            || [gateway, dns]
                .into_iter()
                .any(|value| !value.is_empty() && value.parse::<std::net::Ipv6Addr>().is_err())
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Cloud-Init 静态 IPv6 格式无效",
            ));
        }
    }
    fs::create_dir_all(dest_dir)?;
    let meta = format!(
        "instance-id: {}\nlocal-hostname: {}\n",
        p.instance_id, p.hostname
    );
    fs::write(dest_dir.join("meta-data"), meta)?;

    let mut user = format!(
        "#cloud-config\nhostname: {}\nusers:\n  - name: {}\n    shell: /bin/sh\n",
        p.hostname, p.username
    );
    if !p.ssh_pubkey.trim().is_empty() {
        user.push_str(&format!(
            "    ssh_authorized_keys:\n      - {}\n",
            serde_json::json!(p.ssh_pubkey.trim())
        ));
    }
    if p.use_sudo {
        user.push_str("    sudo: ALL=(ALL) NOPASSWD:ALL\n");
    }
    if p.use_doas {
        user.push_str(&format!(
            "runcmd:\n  - [sh, -c, 'echo \"permit nopass {} as root\" >> /usr/local/etc/doas.conf']\n",
            p.username
        ));
    }
    fs::write(dest_dir.join("user-data"), user)?;

    let mut net = format!(
        "version: 2\nethernets:\n  vmnic:\n    match:\n      macaddress: {}\n",
        serde_json::json!(p.mac)
    );
    if p.static_ipv4.is_none() && p.static_ipv6.is_none() {
        net.push_str("    dhcp4: true\n");
    } else {
        let mut addrs = Vec::new();
        let mut dns = Vec::new();
        if let Some((ip4, _gw4, d4)) = &p.static_ipv4 {
            addrs.push(ip4.as_str());
            if !d4.is_empty() {
                dns.push(d4.as_str());
            }
        }
        if let Some((ip6, _gw6, d6)) = &p.static_ipv6 {
            addrs.push(ip6.as_str());
            if !d6.is_empty() {
                dns.push(d6.as_str());
            }
        }
        net.push_str("    addresses:\n");
        for a in addrs {
            net.push_str(&format!("      - {a}\n"));
        }
        if let Some((_, gw4, _)) = &p.static_ipv4 {
            if !gw4.is_empty() {
                net.push_str(&format!("    gateway4: {gw4}\n"));
            }
        }
        if let Some((_, gw6, _)) = &p.static_ipv6 {
            if !gw6.is_empty() {
                net.push_str(&format!("    gateway6: {gw6}\n"));
            }
        }
        if !dns.is_empty() {
            net.push_str("    nameservers:\n      addresses:\n");
            for d in dns {
                net.push_str(&format!("        - {d}\n"));
            }
        }
    }
    fs::write(dest_dir.join("network-config"), net)?;
    Ok(())
}

pub fn build_cidata_iso(source_dir: &Path, iso_path: &Path) -> Result<(), String> {
    let output = Command::new("/usr/sbin/makefs")
        .args([
            "-t",
            "cd9660",
            "-o",
            "R,L=cidata",
            &iso_path.to_string_lossy(),
            &source_dir.to_string_lossy(),
        ])
        .output()
        .map_err(|e| format!("无法执行 makefs: {e}"))?;
    if !output.status.success() {
        return Err(format!(
            "makefs 生成 seed.iso 失败: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    Ok(())
}

pub async fn download_and_convert_image(
    url: &str,
    images_dir: &Path,
    qemu_img_cmd: &str,
    checksum: &str,
    mut progress: impl FnMut(u64, Option<u64>) + Send,
) -> Result<String, String> {
    if !(url.starts_with("https://") || url.starts_with("http://")) {
        return Err("镜像 URL 只支持 HTTP 或 HTTPS".into());
    }
    let checksum = checksum.trim().to_ascii_lowercase();
    if !checksum.is_empty()
        && (checksum.len() != 64 || !checksum.bytes().all(|b| b.is_ascii_hexdigit()))
    {
        return Err("SHA-256 必须为 64 位十六进制字符串".into());
    }
    let filename = url
        .split(['?', '#'])
        .next()
        .unwrap_or(url)
        .rsplit('/')
        .next()
        .filter(|name| {
            !name.is_empty()
                && name.len() < 160
                && !name.starts_with('.')
                && name
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b".-_".contains(&b))
        })
        .ok_or("镜像 URL 必须包含有效文件名")?;
    fs::create_dir_all(images_dir).map_err(|e| e.to_string())?;
    let stem = filename.strip_suffix(".xz").unwrap_or(filename);
    let stem = stem
        .strip_suffix(".qcow2")
        .or_else(|| stem.strip_suffix(".raw"))
        .unwrap_or(stem);
    let ready = if checksum.is_empty() {
        images_dir.join(format!("{stem}.raw"))
    } else {
        images_dir.join(format!("{stem}.{checksum}.raw"))
    };
    if ready
        .symlink_metadata()
        .is_ok_and(|meta| meta.is_file() && meta.len() > 0)
    {
        return Ok(ready.to_string_lossy().into_owned());
    }
    let work = tempfile::Builder::new()
        .prefix(".image-")
        .tempdir_in(images_dir)
        .map_err(|e| e.to_string())?;
    let mut current = work.path().join(filename);
    let size = tokio::time::timeout(
        Duration::from_secs(8),
        AsyncCommand::new("/usr/bin/fetch")
            .args(["-s", "-T", "3", url])
            .kill_on_drop(true)
            .output(),
    )
    .await
    .ok()
    .and_then(Result::ok)
    .and_then(|out| {
        String::from_utf8_lossy(&out.stdout)
            .trim()
            .parse::<u64>()
            .ok()
    });
    progress(0, size);
    let mut fetch = AsyncCommand::new("/usr/bin/fetch")
        .args(["-n", "-T", "3", "-o"])
        .arg(&current)
        .arg(url)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| e.to_string())?;
    let download = tokio::time::timeout(Duration::from_secs(7200), async {
        let mut tick = tokio::time::interval(Duration::from_millis(500));
        loop {
            tokio::select! {
                status = fetch.wait() => break status,
                _ = tick.tick() => progress(tokio::fs::metadata(&current).await.map_or(0, |info| info.len()), size),
            }
        }
    }).await.map_err(|_| "镜像下载超时")?.map_err(|e| e.to_string())?;
    if !download.success() {
        return Err("fetch 下载失败，请检查 URL 和网络".into());
    }
    if !checksum.is_empty() {
        let output = AsyncCommand::new("/sbin/sha256")
            .arg("-q")
            .arg(&current)
            .kill_on_drop(true)
            .output()
            .await
            .map_err(|e| e.to_string())?;
        if !output.status.success() || String::from_utf8_lossy(&output.stdout).trim() != checksum {
            return Err("镜像 SHA-256 校验失败".into());
        }
    }
    progress(
        tokio::fs::metadata(&current)
            .await
            .map_or(0, |meta| meta.len()),
        size,
    );
    let kind = file_type(&current).await?;
    if kind.contains("XZ compressed") || current.extension().is_some_and(|ext| ext == "xz") {
        run_tool(
            AsyncCommand::new("/usr/bin/xz").arg("-dk").arg(&current),
            "XZ 解压",
        )
        .await?;
        current.set_extension("");
    }
    if file_type(&current).await?.contains("QCOW")
        || current.extension().is_some_and(|ext| ext == "qcow2")
    {
        if !super::freebsd::executable(qemu_img_cmd) {
            return Err("转换 QCOW2 需要安装 qemu-tools".into());
        }
        let output = work.path().join("converted.raw");
        let info = AsyncCommand::new(qemu_img_cmd)
            .args(["info", "--output=json", "-f", "qcow2"])
            .arg(&current)
            .kill_on_drop(true)
            .output()
            .await
            .map_err(|e| e.to_string())?;
        let image: serde_json::Value =
            serde_json::from_slice(&info.stdout).map_err(|_| "无法读取 QCOW2 镜像信息")?;
        if !info.status.success()
            || image.get("backing-filename").is_some()
            || image.pointer("/format-specific/data/data-file").is_some()
        {
            return Err("仅支持不依赖外部数据文件的 QCOW2 镜像".into());
        }
        run_tool(
            AsyncCommand::new(qemu_img_cmd)
                .args(["convert", "-f", "qcow2", "-O", "raw", "-S", "0"])
                .arg(&current)
                .arg(&output),
            "镜像转换",
        )
        .await?;
        current = output;
    }
    if fs::metadata(&current).map_err(|e| e.to_string())?.len() == 0 {
        return Err("下载的镜像为空".into());
    }
    fs::rename(current, &ready).map_err(|e| e.to_string())?;
    Ok(ready.to_string_lossy().into_owned())
}

async fn file_type(path: &Path) -> Result<String, String> {
    let output = AsyncCommand::new("/usr/bin/file")
        .arg("-b")
        .arg(path)
        .kill_on_drop(true)
        .output()
        .await
        .map_err(|e| e.to_string())?;
    if !output.status.success() {
        return Err("无法识别镜像文件".into());
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

async fn run_tool(command: &mut AsyncCommand, label: &str) -> Result<(), String> {
    let output = tokio::time::timeout(
        Duration::from_secs(7200),
        command.kill_on_drop(true).output(),
    )
    .await
    .map_err(|_| format!("{label}超时"))?
    .map_err(|e| format!("{label}: {e}"))?;
    if !output.status.success() {
        return Err(format!(
            "{label}: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    Ok(())
}
