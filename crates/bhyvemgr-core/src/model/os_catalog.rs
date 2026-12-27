use std::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SystemType {
    Bsd,
    Linux,
    Windows,
    Other,
}

impl SystemType {
    pub const ALL: &'static [SystemType] = &[
        SystemType::Bsd,
        SystemType::Linux,
        SystemType::Windows,
        SystemType::Other,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Bsd => "BSD",
            Self::Linux => "Linux",
            Self::Windows => "Windows",
            Self::Other => "Other",
        }
    }

    pub fn parse(s: &str) -> Self {
        match s.trim() {
            "BSD" => Self::Bsd,
            "Linux" => Self::Linux,
            "Windows" => Self::Windows,
            _ => Self::Other,
        }
    }

    pub fn versions(self) -> &'static [&'static str] {
        match self {
            Self::Bsd => &[
                "FreeBSD 14.x",
                "FreeBSD 15.x",
                "FreeBSD 16.x",
                "GhostBSD 26.x",
                "NomadBSD 14.x",
                "NetBSD 10.x",
                "NetBSD 11.x",
                "OpenBSD 8.x",
                "DragonFlyBSD 6.x",
                "Other",
            ],
            Self::Linux => &[
                "Debian 13.x",
                "Ubuntu 24.x",
                "Ubuntu 26.x",
                "Alpinelinux 3.x",
                "Arch Linux 2026x",
                "Fedora 45.x",
                "Rockylinux 9.x",
                "Rockylinux 10.x",
                "Almalinux 9.x",
                "Almalinux 10.x",
                "Kali Linux 2026.x",
                "Other",
            ],
            Self::Windows => &[
                "Windows 10.x",
                "Windows 11.x",
                "Windows Server 2016",
                "Windows Server 2019",
                "Windows Server 2022",
                "Windows Server 2025",
                "Other",
            ],
            Self::Other => &["Haiku", "OmniOS", "Other"],
        }
    }
}

impl fmt::Display for SystemType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

pub struct OsCatalog;
