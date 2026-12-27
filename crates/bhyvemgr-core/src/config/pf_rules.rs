use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::os::unix::fs::DirBuilderExt;
use std::path::Path;
use std::{fs, io};

use crate::config::app_conf::atomic_write;

pub const RULE_KINDS: [&str; 4] = ["nat", "rdr", "pass-in", "pass-out"];

pub fn valid_interface(name: &str) -> bool {
    (1..=15).contains(&name.len())
        && name.as_bytes()[0].is_ascii_lowercase()
        && name
            .bytes()
            .all(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit() || b"_.".contains(&ch))
}

fn valid_port(port: &str) -> bool {
    let checked = |p: &str| p.parse::<u16>().ok().filter(|&value| value > 0);
    if let Some((a, b)) = port.split_once(':') {
        return checked(a).zip(checked(b)).is_some_and(|(a, b)| a <= b);
    }
    checked(port).is_some()
}

fn valid_address(af: &str, address: &str) -> bool {
    if !matches!(af, "inet" | "inet6") {
        return false;
    }
    if address == "any" {
        return true;
    }
    let ipv6 = address
        .parse::<IpAddr>()
        .map(|ip| ip.is_ipv6())
        .or_else(|_| address.parse::<ipnet::IpNet>().map(|n| n.addr().is_ipv6()));
    ipv6.is_ok_and(|ipv6| ipv6 == (af == "inet6"))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PfFilterRule {
    pub af: String,
    pub proto: String,
    pub iface: String,
    pub host: String,
    pub port: String,
}

impl PfFilterRule {
    pub fn valid(&self) -> bool {
        valid_address(&self.af, &self.host)
            && matches!(self.proto.as_str(), "tcp" | "udp")
            && valid_interface(&self.iface)
            && valid_port(&self.port)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PfRedirectRule {
    pub af: String,
    pub proto: String,
    pub src: String,
    pub host_port: String,
    pub vm_port: String,
}

impl PfRedirectRule {
    pub fn valid(&self) -> bool {
        valid_address(&self.af, &self.src)
            && matches!(self.proto.as_str(), "tcp" | "udp")
            && valid_port(&self.host_port)
            && valid_port(&self.vm_port)
    }
}

#[derive(Debug, Clone, Default)]
pub struct VmPfRules {
    pub inbound: Vec<PfFilterRule>,
    pub outbound: Vec<PfFilterRule>,
    pub redirect: Vec<PfRedirectRule>,
    pub external_interface: Option<String>,
    custom: [Vec<String>; 4],
}

impl VmPfRules {
    pub fn load(vm_dir: &Path) -> Self {
        let mut rules = Self::default();
        for (index, kind) in RULE_KINDS.iter().enumerate() {
            let file = fs::read_to_string(vm_dir.join("pf").join(format!("{kind}.rules")))
                .unwrap_or_default();
            for line in file.lines() {
                let terms: Vec<_> = line.split_ascii_whitespace().collect();
                match terms.as_slice() {
                    [
                        "nat",
                        "on",
                        interface,
                        "from",
                        ip,
                        "to",
                        "any",
                        "->",
                        target,
                    ] if *kind == "nat"
                        && valid_interface(interface)
                        && ip.parse::<Ipv4Addr>().is_ok()
                        && target.strip_prefix('(').and_then(|s| s.strip_suffix(')'))
                            == Some(interface) =>
                    {
                        rules.external_interface = Some((*interface).into());
                    }
                    [
                        "rdr",
                        "pass",
                        "on",
                        interface,
                        af,
                        "proto",
                        proto,
                        "from",
                        src,
                        "to",
                        target,
                        "port",
                        host_port,
                        "->",
                        ip,
                        "port",
                        vm_port,
                    ] if *kind == "rdr"
                        && valid_interface(interface)
                        && valid_address(af, ip)
                        && *ip != "any"
                        && target.strip_prefix('(').and_then(|s| s.strip_suffix(')'))
                            == Some(interface) =>
                    {
                        let rule = PfRedirectRule {
                            af: (*af).into(),
                            proto: (*proto).into(),
                            src: (*src).into(),
                            host_port: (*host_port).into(),
                            vm_port: (*vm_port).into(),
                        };
                        if rule.valid() {
                            if rules
                                .external_interface
                                .as_deref()
                                .is_none_or(|old| old == *interface)
                            {
                                rules.external_interface = Some((*interface).into());
                                rules.redirect.push(rule);
                            } else {
                                rules.custom[index].push(line.into());
                            }
                        } else {
                            rules.custom[index].push(line.into());
                        }
                    }
                    _ if matches!(*kind, "pass-in" | "pass-out") => {
                        if let Some(rule) = parse_filter(&terms, *kind == "pass-in") {
                            if *kind == "pass-in" {
                                rules.inbound.push(rule);
                            } else {
                                rules.outbound.push(rule);
                            }
                        } else {
                            rules.custom[index].push(line.into());
                        }
                    }
                    _ => rules.custom[index].push(line.into()),
                }
            }
        }
        rules
    }

    pub fn external<'a>(&'a self, fallback: &'a str) -> &'a str {
        self.external_interface.as_deref().unwrap_or(fallback)
    }

    pub fn render_files(
        &self,
        ext_if: &str,
        ip4: &str,
        ip6: &str,
        nat: bool,
        pf: bool,
    ) -> [String; 4] {
        let ext_if = self.external(ext_if);
        let valid4 = ip4.parse::<Ipv4Addr>().is_ok();
        let valid6 = ip6.parse::<Ipv6Addr>().is_ok();
        let ip = |af: &str| match af {
            "inet" if valid4 => Some(ip4),
            "inet6" if valid6 => Some(ip6),
            _ => None,
        };
        let mut files: [Vec<String>; 4] = std::array::from_fn(|_| Vec::new());
        if nat && valid4 && valid_interface(ext_if) {
            files[0].push(format!("nat on {ext_if} from {ip4} to any -> ({ext_if})"));
        }
        if pf {
            if valid_interface(ext_if) {
                files[1].extend(self.redirect.iter().filter(|r| r.valid()).filter_map(|r| {
                    Some(format!("rdr pass on {ext_if} {} proto {} from {} to ({ext_if}) port {} -> {} port {}",
                        r.af, r.proto, r.src, r.host_port, ip(&r.af)?, r.vm_port))
                }));
            }
            for (index, direction, rules) in [(2, "out", &self.inbound), (3, "in", &self.outbound)]
            {
                files[index].extend(rules.iter().filter(|r| r.valid()).filter_map(|r| {
                    let guest = ip(&r.af)?;
                    let (from, to) = if direction == "out" {
                        (r.host.as_str(), guest)
                    } else {
                        (guest, r.host.as_str())
                    };
                    let flags = if r.proto == "tcp" { " flags S/SA" } else { "" };
                    Some(format!(
                        "pass {direction} on {} {} proto {} from {from} to {to} port {}{flags}",
                        r.iface, r.af, r.proto, r.port
                    ))
                }));
            }
        }
        for (index, lines) in files.iter_mut().enumerate() {
            lines.extend(self.custom[index].iter().cloned());
        }
        files.map(|lines| {
            if lines.iter().all(|line| line.trim().is_empty()) {
                String::new()
            } else {
                lines.join("\n") + "\n"
            }
        })
    }

    pub fn render_preview(
        &self,
        ext_if: &str,
        nat: bool,
        pf: bool,
        ip4: &str,
        ip6: &str,
    ) -> String {
        RULE_KINDS
            .into_iter()
            .zip(self.render_files(ext_if, ip4, ip6, nat, pf))
            .map(|(file, rules)| {
                format!(
                    "# {file}.rules\n{}",
                    if rules.is_empty() {
                        "—"
                    } else {
                        rules.trim_end()
                    }
                )
            })
            .collect::<Vec<_>>()
            .join("\n\n")
    }

    pub fn save_all(
        &self,
        vm_dir: &Path,
        ext_if: &str,
        ip4: &str,
        ip6: &str,
        nat: bool,
        pf: bool,
    ) -> io::Result<()> {
        let dir = vm_dir.join("pf");
        if dir.exists() {
            if !fs::symlink_metadata(&dir)?.is_dir() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "pf 路径不是实际目录",
                ));
            }
        } else {
            fs::DirBuilder::new().mode(0o750).create(&dir)?;
        }
        for (kind, rules) in RULE_KINDS
            .into_iter()
            .zip(self.render_files(ext_if, ip4, ip6, nat, pf))
        {
            let path = dir.join(format!("{kind}.rules"));
            if rules.is_empty() {
                match fs::remove_file(path) {
                    Ok(()) => {}
                    Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                    Err(e) => return Err(e),
                }
            } else {
                atomic_write(&path, &rules)?;
            }
        }
        Ok(())
    }
}

fn parse_filter(terms: &[&str], inbound: bool) -> Option<PfFilterRule> {
    let [
        "pass",
        direction,
        "on",
        iface,
        af,
        "proto",
        proto,
        "from",
        from,
        "to",
        to,
        "port",
        port,
        tail @ ..,
    ] = terms
    else {
        return None;
    };
    if (*direction != if inbound { "out" } else { "in" }) || !matches!(tail, [] | ["flags", "S/SA"])
    {
        return None;
    }
    let (host, guest) = if inbound { (*from, *to) } else { (*to, *from) };
    if !valid_address(af, guest) || guest == "any" {
        return None;
    }
    let rule = PfFilterRule {
        af: (*af).into(),
        proto: (*proto).into(),
        iface: (*iface).into(),
        host: host.into(),
        port: (*port).into(),
    };
    rule.valid().then_some(rule)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn applies_bridge_directions_and_preserves_custom_rules() {
        let temp = tempfile::tempdir().unwrap();
        let rule = PfFilterRule {
            af: "inet".into(),
            proto: "tcp".into(),
            iface: "bhyve0".into(),
            host: "any".into(),
            port: "22".into(),
        };
        let mut rules = VmPfRules::default();
        rules.inbound.push(rule.clone());
        rules.outbound.push(rule);
        let files = rules.render_files("em0", "10.0.0.2", "", true, true);
        assert!(
            files[2].contains(
                "pass out on bhyve0 inet proto tcp from any to 10.0.0.2 port 22 flags S/SA"
            )
        );
        assert!(
            files[3].contains(
                "pass in on bhyve0 inet proto tcp from 10.0.0.2 to any port 22 flags S/SA"
            )
        );
        rules.custom[2].push("# custom".into());
        rules
            .save_all(temp.path(), "em0", "10.0.0.2", "", true, true)
            .unwrap();
        assert_eq!(VmPfRules::load(temp.path()).inbound, rules.inbound);
        assert_eq!(VmPfRules::load(temp.path()).custom[2], ["# custom"]);
    }
}
