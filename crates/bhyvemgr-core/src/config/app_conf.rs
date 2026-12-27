use std::collections::BTreeMap;
use std::io::Write;
use std::os::fd::AsRawFd;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::{fs, io};

pub const COMMON_CONFIG_FILE: &str = "/usr/local/etc/bhyvemgrd/common.conf";
pub const BHYVEMGR_CONFIG_REL: &str = ".config/bhyvemgr/gui.conf";
pub const BHYVEMGRD_SOCKET: &str = "/var/run/bhyvemgrd/bhyvemgrd.sock";
pub const BHYVEMGRD_GROUP: &str = "bhyvemgrd";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThemePreference {
    System,
    Dark,
    Light,
}

impl ThemePreference {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::System => "system",
            Self::Dark => "dark",
            Self::Light => "light",
        }
    }

    pub fn parse(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "dark" => Self::Dark,
            "light" => Self::Light,
            _ => Self::System,
        }
    }

    pub fn label_zh(self) -> &'static str {
        match self {
            Self::System => "随系统",
            Self::Dark => "深色",
            Self::Light => "浅色",
        }
    }
}

impl std::fmt::Display for ThemePreference {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.label_zh())
    }
}

#[derive(Debug, Clone)]
pub struct AppConfig {
    pub use_dnsmasq: bool,
    pub use_sudo: bool,
    pub use_zfs: bool,
    pub use_systray: bool,
    pub use_ipv6: bool,
    pub use_pf: bool,
    pub vm_path: String,
    pub cloudvm_images_path: String,
    pub language: String,
    pub theme_mode: ThemePreference,
    pub window_width: f32,
    pub window_height: f32,
    pub breeze_csd: bool,

    pub bhyve_cmd: String,
    pub bhyvectl_cmd: String,
    pub bhyveload_cmd: String,

    pub qemu_img_cmd: String,
    pub swtpm_cmd: String,
    pub swtpm_ioctl_cmd: String,

    pub bridge_interface: String,
    pub subnet: String,
    pub ipv6_prefix: String,
    pub external_interface: String,
    pub external_ipv4: String,
    pub external_ipv6: String,

    pub vncviewer_cmd: String,
    pub xfreerdp_cmd: String,
    pub xfreerdp_args: String,

    pub zfs_zpool: String,
    pub zfs_create_options: String,
}

impl Default for AppConfig {
    fn default() -> Self {
        let home = std::env::var("HOME").unwrap_or_else(|_| "/tmp".into());
        Self {
            use_dnsmasq: true,
            use_sudo: true,
            use_zfs: true,
            use_systray: true,
            use_ipv6: false,
            use_pf: false,
            vm_path: "/zroot/bhyvemgr".into(),
            cloudvm_images_path: format!("{home}/.bhyvemgr"),
            language: "en".into(),
            theme_mode: ThemePreference::System,
            window_width: 1280.0,
            window_height: 800.0,
            breeze_csd: false,
            bhyve_cmd: "/usr/sbin/bhyve".into(),
            bhyvectl_cmd: "/usr/sbin/bhyvectl".into(),
            bhyveload_cmd: "/usr/sbin/bhyveload".into(),
            qemu_img_cmd: "/usr/local/bin/qemu-img".into(),
            swtpm_cmd: "/usr/local/bin/swtpm".into(),
            swtpm_ioctl_cmd: "/usr/local/bin/swtpm_ioctl".into(),
            bridge_interface: "bhyve0".into(),
            subnet: "10.0.0.0/24".into(),
            ipv6_prefix: "fd92:5e7a:bd00:1::".into(),
            external_interface: String::new(),
            external_ipv4: String::new(),
            external_ipv6: String::new(),
            vncviewer_cmd: "/usr/local/bin/vncviewer".into(),
            xfreerdp_cmd: "/usr/local/bin/xfreerdp3".into(),
            xfreerdp_args:
                "/cert:tofu /sound:sys:oss /network:lan /bpp:32 /gfx:rfx:on /log-level:ERROR".into(),
            zfs_zpool: "zroot".into(),
            zfs_create_options: "-o compress=lz4".into(),
        }
    }
}

impl AppConfig {
    pub fn gui_conf_path() -> PathBuf {
        let home = std::env::var("HOME").unwrap_or_else(|_| "/tmp".into());
        PathBuf::from(home).join(BHYVEMGR_CONFIG_REL)
    }

    pub fn load_or_default() -> Self {
        let mut cfg = Self::default();
        if let Some(pool) = crate::sys::zfs::list_zpools().into_iter().next() {
            cfg.vm_path = format!("/{pool}/bhyvemgr");
            cfg.zfs_zpool = pool;
        } else {
            cfg.use_zfs = false;
            cfg.vm_path = "/usr/local/bhyvemgr".into();
            cfg.zfs_create_options = "-o compress=lz4 -o atime=off".into();
        }
        let gui_path = Self::gui_conf_path();
        if let Ok(content) = fs::read_to_string(&gui_path) {
            let ini = parse_ini(&content);
            let get = |sec: &str, key: &str| -> Option<&str> {
                ini.get(sec).and_then(|m| m.get(key)).map(|s| s.as_str())
            };
            if let Some(v) = get("general", "use_dnsmasq") {
                cfg.use_dnsmasq = parse_bool(v);
            }
            if let Some(v) = get("general", "use_sudo") {
                cfg.use_sudo = parse_bool(v);
            }
            if let Some(v) = get("general", "use_zfs") {
                cfg.use_zfs = parse_bool(v);
            }
            if let Some(v) = get("general", "use_systray") {
                cfg.use_systray = parse_bool(v);
            }
            if let Some(v) = get("general", "use_ipv6") {
                cfg.use_ipv6 = parse_bool(v);
            }
            if let Some(v) = get("general", "use_pf") {
                cfg.use_pf = parse_bool(v);
            }
            if let Some(v) = get("general", "vm_path") {
                if !v.is_empty() {
                    cfg.vm_path = v.to_string();
                }
            }
            if let Some(v) = get("general", "cloudvm_images_path") {
                cfg.cloudvm_images_path = v.to_string();
            }
            if let Some(v) = get("general", "language") {
                cfg.language = v.to_string();
            }
            if let Some(v) =
                get("bhyvemgr-rs", "theme_mode").or_else(|| get("general", "theme_mode"))
            {
                cfg.theme_mode = ThemePreference::parse(v);
            }
            cfg.window_width = read_dimension(get("bhyvemgr-rs", "window_width"), 920.0, 1280.0);
            cfg.window_height = read_dimension(get("bhyvemgr-rs", "window_height"), 620.0, 800.0);
            cfg.breeze_csd = get("bhyvemgr-rs", "csd") == Some("breeze");
            if let Some(v) = get("bhyve-tools", "bhyve_cmd") {
                cfg.bhyve_cmd = v.to_string();
            }
            if let Some(v) = get("bhyve-tools", "bhyvectl_cmd") {
                cfg.bhyvectl_cmd = v.to_string();
            }
            if let Some(v) = get("bhyve-tools", "bhyveload_cmd") {
                cfg.bhyveload_cmd = v.to_string();
            }
            if let Some(v) = get("extra-tools", "qemu-img_cmd") {
                cfg.qemu_img_cmd = v.to_string();
            }
            if let Some(v) = get("extra-tools", "swtpm_cmd") {
                cfg.swtpm_cmd = v.to_string();
            }
            if let Some(v) = get("extra-tools", "swtpm_ioctl_cmd") {
                cfg.swtpm_ioctl_cmd = v.to_string();
            }
            if let Some(v) = get("network", "bridge_interface") {
                cfg.bridge_interface = v.to_string();
            }
            if let Some(v) = get("network", "subnet") {
                cfg.subnet = v.to_string();
            }
            if let Some(v) = get("network", "ipv6_prefix") {
                cfg.ipv6_prefix = v.to_string();
            }
            if let Some(v) = get("network", "external_interface") {
                cfg.external_interface = v.to_string();
            }
            if let Some(v) = get("network", "external_ipv4") {
                cfg.external_ipv4 = v.to_string();
            }
            if let Some(v) = get("network", "external_ipv6") {
                cfg.external_ipv6 = v.to_string();
            }
            if let Some(v) = get("remote-tools", "vncviewer_cmd") {
                cfg.vncviewer_cmd = v.to_string();
            }
            if let Some(v) = get("remote-tools", "xfreerdp_cmd") {
                cfg.xfreerdp_cmd = v.to_string();
            }
            if let Some(v) = get("remote-tools", "xfreerdp_args") {
                cfg.xfreerdp_args = v.to_string();
            }
            if let Some(v) = get("zfs", "zfs_zpool") {
                cfg.zfs_zpool = v.to_string();
            }
            if let Some(v) = get("zfs", "zfs_create_options") {
                cfg.zfs_create_options = v.to_string();
            }
        }
        if let Ok(common_content) = fs::read_to_string(COMMON_CONFIG_FILE) {
            let ini = parse_ini(&common_content);
            if let Some(v) = ini.get("common").and_then(|m| m.get("vm_path")) {
                if !v.is_empty() {
                    cfg.vm_path = v.clone();
                }
            }
        }
        cfg
    }

    pub fn initialize_files(&self) -> io::Result<()> {
        if !Self::gui_conf_path().exists() {
            self.save()?;
        }
        let path = Path::new(COMMON_CONFIG_FILE);
        if !path.exists() && path.parent().is_some_and(Path::is_dir) {
            self.save_common_path()?;
        }
        Ok(())
    }

    pub fn save_common_path(&self) -> io::Result<()> {
        if !valid_vm_root(&self.vm_path) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "vm_path 必须为含 /bhyvemgr 的绝对路径",
            ));
        }
        update_ini(
            Path::new(COMMON_CONFIG_FILE),
            &format!("[common]\nvm_path={}\n", self.vm_path),
        )
    }

    pub fn save(&self) -> Result<(), std::io::Error> {
        let yn = |b: bool| if b { "yes" } else { "no" };
        let gui_path = Self::gui_conf_path();
        if let Some(parent) = gui_path.parent() {
            fs::create_dir_all(parent)?;
        }
        let gui_text = format!(
            "[general]\n\
             use_dnsmasq={}\n\
             use_zfs={}\n\
             use_systray={}\n\
             use_ipv6={}\n\
             use_pf={}\n\
             use_sudo={}\n\
             vm_path={}\n\
             cloudvm_images_path={}\n\
             language={}\n\n\
             [bhyve-tools]\n\
             bhyve_cmd={}\n\
             bhyvectl_cmd={}\n\
             bhyveload_cmd={}\n\n\
             [extra-tools]\n\
             qemu-img_cmd={}\n\
             swtpm_cmd={}\n\
             swtpm_ioctl_cmd={}\n\n\
             [network]\n\
             bridge_interface={}\n\
             subnet={}\n\
             ipv6_prefix={}\n\
             external_interface={}\n\
             external_ipv4={}\n\
             external_ipv6={}\n\n\
             [remote-tools]\n\
             vncviewer_cmd={}\n\
             xfreerdp_cmd={}\n\
             xfreerdp_args={}\n\n\
             [zfs]\n\
             zfs_zpool={}\n\
             zfs_create_options={}\n\n\
             [bhyvemgr-rs]\n\
             theme_mode={}\n\
             window_width={}\n\
             window_height={}\n\
             csd={}\n",
            yn(self.use_dnsmasq),
            yn(self.use_zfs),
            yn(self.use_systray),
            yn(self.use_ipv6),
            yn(self.use_pf),
            yn(self.use_sudo),
            self.vm_path,
            self.cloudvm_images_path,
            self.language,
            self.bhyve_cmd,
            self.bhyvectl_cmd,
            self.bhyveload_cmd,
            self.qemu_img_cmd,
            self.swtpm_cmd,
            self.swtpm_ioctl_cmd,
            self.bridge_interface,
            self.subnet,
            self.ipv6_prefix,
            self.external_interface,
            self.external_ipv4,
            self.external_ipv6,
            self.vncviewer_cmd,
            self.xfreerdp_cmd,
            self.xfreerdp_args,
            self.zfs_zpool,
            self.zfs_create_options,
            self.theme_mode.as_str(),
            self.window_width as u32,
            self.window_height as u32,
            if self.breeze_csd { "breeze" } else { "off" },
        );
        update_ini(&gui_path, &gui_text)
    }

    pub fn save_theme(&self) -> io::Result<()> {
        update_ini(
            &Self::gui_conf_path(),
            &format!("[bhyvemgr-rs]\ntheme_mode={}\n", self.theme_mode.as_str()),
        )
    }

    pub fn save_window_size(&self) -> io::Result<()> {
        update_ini(
            &Self::gui_conf_path(),
            &format!(
                "[bhyvemgr-rs]\nwindow_width={}\nwindow_height={}\n",
                self.window_width as u32, self.window_height as u32
            ),
        )
    }
}

fn read_dimension(value: Option<&str>, minimum: f32, default: f32) -> f32 {
    value
        .and_then(|n| n.parse::<f32>().ok())
        .filter(|n| (minimum..=8192.0).contains(n))
        .unwrap_or(default)
}

pub fn valid_vm_root(path: &str) -> bool {
    path.starts_with('/')
        && path.contains("/bhyvemgr")
        && !path.ends_with('/')
        && !path.contains("//")
        && path
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"/._-".contains(&b))
        && path.split('/').all(|part| part != "." && part != "..")
}

pub(crate) fn parse_bool(value: &str) -> bool {
    matches!(
        value.to_ascii_lowercase().as_str(),
        "yes" | "true" | "on" | "1"
    )
}

pub(crate) fn atomic_write(path: &Path, contents: &str) -> io::Result<()> {
    atomic_write_mode(path, contents, 0o640)
}

pub(crate) fn atomic_write_mode(path: &Path, contents: &str, mode: u32) -> io::Result<()> {
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    let mut file = tempfile::NamedTempFile::new_in(parent)?;
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_file() => {
            let current = file.as_file().metadata()?;
            if (current.uid(), current.gid()) != (metadata.uid(), metadata.gid()) {
                let result = unsafe {
                    libc::fchown(file.as_file().as_raw_fd(), metadata.uid(), metadata.gid())
                };
                if result != 0 {
                    return Err(io::Error::last_os_error());
                }
            }
            file.as_file().set_permissions(metadata.permissions())?;
        }
        Ok(_) => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "配置目标不是普通文件",
            ));
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => file
            .as_file()
            .set_permissions(fs::Permissions::from_mode(mode))?,
        Err(e) => return Err(e),
    }
    file.write_all(contents.as_bytes())?;
    file.as_file().sync_all()?;
    file.persist(path).map_err(|e| e.error)?;
    Ok(())
}

pub(crate) fn update_ini(path: &Path, updates: &str) -> io::Result<()> {
    update_ini_removing(path, updates, &[])
}

pub(crate) fn update_ini_removing(
    path: &Path,
    updates: &str,
    remove: &[(&str, &str)],
) -> io::Result<()> {
    let original = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(e),
    };
    let mut remaining = parse_ini(updates);
    let mut output = Vec::new();
    let mut section = "";
    let mut last_key_pos = 0;
    let append = |lines: &mut Vec<String>,
                  at: usize,
                  section: &str,
                  remaining: &mut BTreeMap<String, BTreeMap<String, String>>| {
        if let Some(values) = remaining.remove(section) {
            lines.splice(
                at..at,
                values
                    .into_iter()
                    .map(|(key, value)| format!("{key}={value}")),
            );
        }
    };
    for line in original.lines() {
        let trimmed = line.trim();
        if let Some(name) = trimmed.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
            append(&mut output, last_key_pos, section, &mut remaining);
            section = name.trim();
            last_key_pos = output.len() + 1;
        } else if !trimmed.starts_with(['#', ';']) {
            if let Some((key, _)) = trimmed.split_once('=') {
                let key = key.trim();
                if remove.contains(&(section, key)) {
                    continue;
                }
                last_key_pos = output.len() + 1;
                if let Some(value) = remaining
                    .get_mut(section)
                    .and_then(|items| items.remove(key))
                {
                    output.push(format!("{key}={value}"));
                    continue;
                }
            }
        }
        output.push(line.to_owned());
    }
    append(&mut output, last_key_pos, section, &mut remaining);
    for (section, values) in remaining {
        if !values.is_empty() {
            if !output.is_empty() {
                output.push(String::new());
            }
            output.push(format!("[{section}]"));
            output.extend(
                values
                    .into_iter()
                    .map(|(key, value)| format!("{key}={value}")),
            );
        }
    }
    fs::create_dir_all(path.parent().unwrap_or_else(|| Path::new(".")))?;
    atomic_write(path, &(output.join("\n") + "\n"))
}

pub fn parse_ini(input: &str) -> BTreeMap<String, BTreeMap<String, String>> {
    let mut map: BTreeMap<String, BTreeMap<String, String>> = BTreeMap::new();
    let mut current_section = String::new();
    for raw_line in input.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            current_section = line[1..line.len() - 1].trim().to_string();
            map.entry(current_section.clone()).or_default();
        } else if let Some((k, v)) = line.split_once('=') {
            map.entry(current_section.clone())
                .or_default()
                .entry(k.trim().to_string())
                .or_insert_with(|| v.trim().to_string());
        }
    }
    map
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ini_keeps_annotations_and_first_duplicate() {
        let temp = tempfile::tempdir().unwrap();
        let file = temp.path().join("gui.conf");
        fs::write(
            &file,
            "[general]\nname=one\nname=two\n# keep\n\n[private]\nversion=4\n",
        )
        .unwrap();
        update_ini(&file, "[general]\nname=new\nnew_key=yes\n").unwrap();
        let text = fs::read_to_string(file).unwrap();
        assert_eq!(
            text,
            "[general]\nname=new\nname=two\nnew_key=yes\n# keep\n\n[private]\nversion=4\n"
        );
        assert_eq!(parse_ini(&text)["general"]["name"], "new");
    }
}
