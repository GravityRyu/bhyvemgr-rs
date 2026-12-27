use std::collections::HashSet;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::path::{Path, PathBuf};
use std::{fs, io};

use ipnet::Ipv4Net;

use crate::config::app_conf::{AppConfig, BHYVEMGRD_GROUP, atomic_write_mode};
use crate::config::vm_meta::VmMeta;
use crate::ipc::client::BhyvemgrdClient;
use crate::model::{device::BhyveDevice, vm::VmSession};

const DHCP: &str = "/usr/local/etc/dnsmasq.d/bhyvemgr-dhcp";
const HOSTS: &str = "/usr/local/etc/dnsmasq.d/bhyvemgr-host";
// Each allocation scans the records left by previous VM operations.
static RECORD_UPDATES: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

pub async fn assign(
    client: &BhyvemgrdClient,
    cfg: &AppConfig,
    vm: &mut VmSession,
) -> Result<(), String> {
    assign_records(client, cfg, vm, false).await?;
    vm.meta
        .save_to_file(
            &Path::new(&cfg.vm_path)
                .join(&vm.vm_id)
                .join(format!("{}.conf", vm.vm_id)),
        )
        .map_err(|error| error.to_string())
}

pub(super) async fn assign_records(
    client: &BhyvemgrdClient,
    cfg: &AppConfig,
    vm: &mut VmSession,
    static_ipv4: bool,
) -> Result<(), String> {
    if !cfg.use_dnsmasq {
        return Ok(());
    }
    if !super::freebsd::executable("/usr/local/sbin/dnsmasq") {
        return Err("已启用 dnsmasq，但未找到程序".into());
    }
    let Some(nic) = vm.bhyve.devices.iter().find_map(|dev| match dev {
        BhyveDevice::Network(nic) => Some(nic),
        _ => None,
    }) else {
        return Ok(());
    };
    let _records = RECORD_UPDATES.lock().await;
    let mac = parse_mac(&nic.mac).ok_or("dnsmasq 需要有效的 MAC 地址")?;
    let subnet: Ipv4Net = cfg
        .subnet
        .parse()
        .map_err(|_| "dnsmasq IPv4 子网格式不正确")?;
    let mut used = HashSet::new();
    for dir in fs::read_dir(&cfg.vm_path)
        .map_err(|e| e.to_string())?
        .flatten()
    {
        let name = dir.file_name();
        let Some(name) = name.to_str() else { continue };
        if name != vm.vm_id {
            if let Ok(meta) = VmMeta::load_from_file(&dir.path().join(format!("{name}.conf")), name)
            {
                if let Ok(ip) = meta.ipaddress.parse() {
                    used.insert(ip);
                }
            }
        }
    }
    let filename = format!("{}.conf", vm.vm_id);
    for path in [DHCP, HOSTS] {
        if !Path::new(path).exists() {
            client
                .fs_mkdir(path, "root", BHYVEMGRD_GROUP, "775")
                .await
                .map_err(|e| e.to_string())?;
        }
        for file in fs::read_dir(path).map_err(|e| e.to_string())?.flatten() {
            if file.file_name() == filename.as_str() {
                continue;
            }
            if let Ok(data) = fs::read_to_string(file.path()) {
                used.extend(
                    data.split(|ch: char| ch == ',' || ch.is_ascii_whitespace())
                        .filter_map(|field| field.parse::<Ipv4Addr>().ok()),
                );
            }
        }
    }
    used.extend(
        super::freebsd::interfaces()
            .into_iter()
            .filter_map(|(iface, ip)| match ip {
                Some(IpAddr::V4(ip)) if iface == cfg.bridge_interface => Some(ip),
                _ => None,
            }),
    );
    let ip = if vm.meta.ipaddress.is_empty() {
        allocate_ipv4(subnet, &used).ok_or("dnsmasq 子网没有可用的 IPv4 地址")?
    } else {
        let ip = vm
            .meta
            .ipaddress
            .parse()
            .map_err(|_| "虚拟机 IPv4 格式不正确")?;
        if used.contains(&ip)
            || !subnet.contains(&ip)
            || ip == subnet.network()
            || ip == subnet.broadcast()
            || subnet.hosts().next() == Some(ip)
        {
            return Err("虚拟机 IPv4 不在可分配范围内，或已被占用".into());
        }
        ip
    };
    let dhcp = Path::new(DHCP).join(&filename);
    let host = Path::new(HOSTS).join(&filename);
    let mut host_text = String::new();
    let static_ipv4 = static_ipv4
        || fs::read_to_string(&host).is_ok_and(|lines| {
            lines.lines().any(|line| {
                line.split_ascii_whitespace()
                    .next()
                    .is_some_and(|s| s.parse::<Ipv4Addr>().is_ok())
            })
        });
    if static_ipv4 {
        host_text.push_str(&format!("{ip} {}\n", vm.vm_id));
    }
    if cfg.use_ipv6 && vm.meta.ipv6 {
        let prefix = cfg.ipv6_prefix.parse().map_err(|_| "IPv6 前缀格式不正确")?;
        let ip6 = eui64(prefix, mac);
        vm.meta.ip6address = ip6.to_string();
        host_text.push_str(&format!("{ip6} {}\n", vm.vm_id));
    }
    let mac = mac.map(|octet| format!("{octet:02x}")).join(":");
    let dhcp_text = if static_ipv4 {
        String::new()
    } else {
        format!("{mac},{},{ip}\n", vm.vm_id)
    };
    commit(client, [(dhcp, dhcp_text), (host, host_text)]).await?;
    vm.meta.ipaddress = ip.to_string();
    Ok(())
}

pub(super) async fn remove_records(client: &BhyvemgrdClient, id: &str) -> Result<(), String> {
    let _records = RECORD_UPDATES.lock().await;
    commit(client, paths(id).map(|path| (path, String::new()))).await
}

pub(super) async fn rename_records(
    client: &BhyvemgrdClient,
    old: &str,
    new: &str,
) -> Result<(), String> {
    let _records = RECORD_UPDATES.lock().await;
    let mut changes = Vec::new();
    for (old_file, new_file) in paths(old).into_iter().zip(paths(new)) {
        let Some(contents) = read_record(&old_file)? else {
            continue;
        };
        if new_file.exists() {
            return Err(format!("dnsmasq 条目已存在：{}", new_file.display()));
        }
        let replaced = contents
            .lines()
            .map(|line| {
                let fields: Vec<_> = line.split(',').collect();
                if let [mac, vm, address] = fields.as_slice() {
                    if *vm == old {
                        return format!("{mac},{new},{address}");
                    }
                }
                let fields: Vec<_> = line.split_ascii_whitespace().collect();
                if let [address, vm] = fields.as_slice() {
                    if *vm == old {
                        return format!("{address} {new}");
                    }
                }
                line.to_owned()
            })
            .collect::<Vec<_>>()
            .join("\n")
            + "\n";
        changes.extend([(new_file, replaced), (old_file, String::new())]);
    }
    commit(client, changes).await
}

fn paths(id: &str) -> [PathBuf; 2] {
    [DHCP, HOSTS].map(|dir| Path::new(dir).join(format!("{id}.conf")))
}

async fn commit(
    client: &BhyvemgrdClient,
    changes: impl IntoIterator<Item = (PathBuf, String)>,
) -> Result<(), String> {
    let mut undo = Vec::new();
    let result = async {
        for (path, contents) in changes {
            let original = read_record(&path)?;
            if original.as_deref().unwrap_or("") == contents {
                continue;
            }
            write_record(&path, &contents).map_err(|e| format!("{}: {e}", path.display()))?;
            undo.push((path, original));
        }
        if !undo.is_empty() {
            client
                .service_restart("dnsmasq")
                .await
                .map_err(|e| e.to_string())?;
        }
        Ok(())
    }
    .await;
    if result.is_err() {
        for (path, contents) in undo.into_iter().rev() {
            if let Err(error) = write_record(&path, contents.as_deref().unwrap_or("")) {
                tracing::warn!(path = %path.display(), %error, "restore dnsmasq record");
            }
        }
    }
    result
}

fn read_record(path: &Path) -> Result<Option<String>, String> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.is_file() => fs::read_to_string(path)
            .map(Some)
            .map_err(|e| format!("{}: {e}", path.display())),
        Ok(_) => Err(format!("{} 不是普通文件", path.display())),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("{}: {e}", path.display())),
    }
}

fn write_record(path: &Path, contents: &str) -> io::Result<()> {
    if contents.is_empty() {
        fs::remove_file(path).or_else(|e| {
            if e.kind() == io::ErrorKind::NotFound {
                Ok(())
            } else {
                Err(e)
            }
        })
    } else {
        atomic_write_mode(path, contents, 0o644)
    }
}

pub(super) fn allocate_ipv4(subnet: Ipv4Net, used: &HashSet<Ipv4Addr>) -> Option<Ipv4Addr> {
    subnet.hosts().skip(1).find(|ip| !used.contains(ip))
}

pub(crate) fn eui64(prefix: Ipv6Addr, mac: [u8; 6]) -> Ipv6Addr {
    let mut address = prefix.octets();
    address[8..].copy_from_slice(&[
        mac[0] ^ 2,
        mac[1],
        mac[2],
        0xff,
        0xfe,
        mac[3],
        mac[4],
        mac[5],
    ]);
    Ipv6Addr::from(address)
}

fn parse_mac(mac: &str) -> Option<[u8; 6]> {
    let mut octets = [0; 6];
    let mut parts = mac.split(':');
    for octet in &mut octets {
        let part = parts.next()?;
        if part.len() != 2 {
            return None;
        }
        *octet = u8::from_str_radix(part, 16).ok()?;
    }
    (parts.next().is_none() && octets[0] & 1 == 0).then_some(octets)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn allocates_across_octets_on_22_and_respects_28_boundary() {
        let net: Ipv4Net = "10.0.4.0/22".parse().unwrap();
        let used = net.hosts().skip(1).take(254).collect();
        assert_eq!(allocate_ipv4(net, &used), Some("10.0.5.0".parse().unwrap()));
        let net: Ipv4Net = "10.0.0.32/28".parse().unwrap();
        assert_eq!(allocate_ipv4(net, &net.hosts().collect()), None);
    }

    #[test]
    fn forms_the_documented_eui64() {
        let ip = eui64(
            "fd92:5e7a:bd00:1::".parse().unwrap(),
            [0x58, 0x9c, 0xfc, 0x0a, 0x1b, 0x2c],
        );
        assert_eq!(
            ip,
            "fd92:5e7a:bd00:1:5a9c:fcff:fe0a:1b2c"
                .parse::<Ipv6Addr>()
                .unwrap()
        );
    }
}
