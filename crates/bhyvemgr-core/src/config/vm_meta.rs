use std::fs;
use std::path::Path;

use crate::config::app_conf::{parse_bool, parse_ini, update_ini_removing};
use crate::model::os_catalog::SystemType;

#[derive(Debug, Clone)]
pub struct VmMeta {
    pub name: String,
    /// Uppercase GUI display name (compatible with lowercase `bhyvemgrd` vm_id).
    pub display_name: String,
    pub description: String,
    pub uuid: String,
    pub config_path: String,
    pub system_type: SystemType,
    pub system_version: String,
    pub image: String,
    pub ipaddress: String,
    pub ip6address: String,
    pub rdp: bool,
    pub ipv6: bool,
    pub nat: bool,
    pub pf: bool,
}

impl Default for VmMeta {
    fn default() -> Self {
        Self {
            name: String::new(),
            display_name: String::new(),
            description: String::new(),
            uuid: String::new(),
            config_path: String::new(),
            system_type: SystemType::Bsd,
            system_version: "FreeBSD 15.x".into(),
            image: "0".into(),
            ipaddress: String::new(),
            ip6address: String::new(),
            rdp: false,
            ipv6: false,
            nat: false,
            pf: false,
        }
    }
}

impl VmMeta {
    pub fn load_from_file(path: &Path, vm_id: &str) -> Result<Self, std::io::Error> {
        let content = fs::read_to_string(path)?;
        let ini = parse_ini(&content);
        let get = |key: &str| -> String {
            ini.get("general")
                .and_then(|m| m.get(key))
                .cloned()
                .unwrap_or_default()
        };
        let as_bool = |key: &str| parse_bool(&get(key));
        let raw_name = get("name");
        let name = if raw_name.is_empty() {
            vm_id.to_string()
        } else {
            raw_name
        };
        let disp = get("display_name");
        let display_name = if disp.is_empty() {
            vm_id.to_ascii_uppercase()
        } else {
            disp.to_ascii_uppercase()
        };
        Ok(Self {
            name,
            display_name,
            description: get("description"),
            uuid: get("uuid"),
            config_path: get("config_path"),
            system_type: SystemType::parse(&get("type")),
            system_version: get("version"),
            image: get("image"),
            ipaddress: get("ipaddress"),
            ip6address: get("ip6address"),
            rdp: as_bool("rdp"),
            ipv6: as_bool("ipv6"),
            nat: as_bool("nat"),
            pf: as_bool("pf"),
        })
    }

    pub fn save_to_file(&self, path: &Path) -> Result<(), std::io::Error> {
        let tf = |b: bool| if b { "True" } else { "False" };
        let body = format!(
            "[general]\n\
             name={}\n\
             display_name={}\n\
             description={}\n\
             uuid={}\n\
             config_path={}\n\
             type={}\n\
             version={}\n\
             image={}\n\
             ipaddress={}\n\
             ip6address={}\n\
             rdp={}\n\
             ipv6={}\n\
             nat={}\n\
             pf={}\n",
            self.name,
            if self.display_name.is_empty() {
                self.name.to_ascii_uppercase()
            } else {
                self.display_name.to_ascii_uppercase()
            },
            self.description.replace(['\r', '\n'], ""),
            self.uuid,
            self.config_path,
            self.system_type.as_str(),
            self.system_version,
            self.image,
            self.ipaddress,
            self.ip6address,
            tf(self.rdp),
            tf(self.ipv6),
            tf(self.nat),
            tf(self.pf),
        );
        let absent: Vec<_> = [
            ("ipaddress", &self.ipaddress),
            ("ip6address", &self.ip6address),
        ]
        .into_iter()
        .filter_map(|(key, ip)| ip.is_empty().then_some(("general", key)))
        .collect();
        let body = body
            .lines()
            .filter(|line| {
                !line
                    .split_once('=')
                    .is_some_and(|(key, _)| absent.contains(&("general", key)))
            })
            .collect::<Vec<_>>()
            .join("\n");
        update_ini_removing(path, &body, &absent)
    }
}
