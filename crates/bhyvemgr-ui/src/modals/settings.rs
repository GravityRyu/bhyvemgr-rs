use crate::{theme, widgets::checkbox};
use bhyvemgr_core::config::app_conf::{AppConfig, ThemePreference};
use iced::widget::{
    Space, button, column, container, pick_list, row, scrollable, text, text_input,
};
use iced::{Alignment, Element, Length};

use crate::app::Message;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsSection {
    GeneralZfs,
    NetworkPf,
    ToolPaths,
    Diagnostics,
}

#[derive(Debug, Clone)]
pub enum SettingsMsg {
    Section(SettingsSection),
    VmPath(String),
    ImagesPath(String),
    UseZfs(bool),
    ZfsPool(String),
    ZfsOpts(String),
    UseDnsmasq(bool),
    UseIpv6(bool),
    UsePf(bool),
    ThemePref(ThemePreference),
    BridgeIf(String),
    Subnet(String),
    Ipv6Prefix(String),
    MakeIpv6Prefix,
    ExtIf(String),
    ExtIp4(String),
    RdpArgs(String),
    Tool(Tool, String),
    BreezeCsd(bool),
    Save,
}

#[derive(Debug, Clone, Copy)]
pub enum Tool {
    Bhyve,
    Bhyvectl,
    Bhyveload,
    QemuImg,
    Swtpm,
    SwtpmIoctl,
    Vnc,
    Rdp,
}

#[derive(Default)]
pub struct SettingsChecks {
    pub tools: [bool; 8],
    root_mode: String,
    socket_mode: Option<String>,
    in_group: bool,
}

impl SettingsChecks {
    pub fn scan(cfg: &AppConfig) -> Self {
        use bhyvemgr_core::sys::freebsd::{executable, in_bhyvemgrd_group};
        use std::os::unix::fs::PermissionsExt;
        let root_mode = std::fs::read_to_string("/usr/local/etc/bhyvemgrd/daemon.conf")
            .ok()
            .and_then(|text| {
                bhyvemgr_core::config::app_conf::parse_ini(&text)
                    .get("daemon")?
                    .get("root_mode")
                    .cloned()
            })
            .unwrap_or_else(|| "mdo".into());
        let socket_mode =
            std::fs::symlink_metadata(bhyvemgr_core::config::app_conf::BHYVEMGRD_SOCKET)
                .ok()
                .map(|meta| format!("{:04o}", meta.permissions().mode() & 0o777));
        let mut tools = [false; 8];
        for (_, path, tool) in tool_paths(cfg) {
            tools[tool as usize] = executable(path);
        }
        Self {
            root_mode,
            socket_mode,
            in_group: in_bhyvemgrd_group(),
            tools,
        }
    }
}

fn tool_paths(cfg: &AppConfig) -> [(&'static str, &str, Tool); 8] {
    [
        ("bhyve", &cfg.bhyve_cmd, Tool::Bhyve),
        ("bhyvectl", &cfg.bhyvectl_cmd, Tool::Bhyvectl),
        ("bhyveload", &cfg.bhyveload_cmd, Tool::Bhyveload),
        ("qemu-img", &cfg.qemu_img_cmd, Tool::QemuImg),
        ("swtpm", &cfg.swtpm_cmd, Tool::Swtpm),
        ("swtpm_ioctl", &cfg.swtpm_ioctl_cmd, Tool::SwtpmIoctl),
        ("vncviewer", &cfg.vncviewer_cmd, Tool::Vnc),
        ("xfreerdp3", &cfg.xfreerdp_cmd, Tool::Rdp),
    ]
}

pub fn view_settings_modal<'a>(
    cfg: &'a AppConfig,
    section: SettingsSection,
    system_theme: dark_light::Mode,
    osrel: u64,
    checks: &'a SettingsChecks,
) -> Element<'a, Message> {
    let nav_btn = |sec: SettingsSection, label: &'static str| {
        let b = button(text(label).size(12))
            .width(Length::Fill)
            .padding([7, 10])
            .on_press(Message::Settings(SettingsMsg::Section(sec)));
        if section == sec {
            b.style(theme::selected)
        } else {
            b.style(theme::tool)
        }
    };

    let nav = column![
        nav_btn(SettingsSection::GeneralZfs, "常规与 ZFS"),
        nav_btn(SettingsSection::NetworkPf, "网桥与 PF/NAT"),
        nav_btn(SettingsSection::ToolPaths, "依赖工具路径"),
        nav_btn(SettingsSection::Diagnostics, "诊断"),
    ]
    .spacing(6)
    .width(Length::Fixed(160.0));

    let body: Element<'_, Message> = match section {
        SettingsSection::GeneralZfs => {
            let themes = vec![
                ThemePreference::System,
                ThemePreference::Dark,
                ThemePreference::Light,
            ];
            let cur_label = cfg.theme_mode;
            column![
                row![
                    column![
                        text("主题外观 (默认随系统)").size(12),
                        pick_list(themes, Some(cur_label), |t| {
                            Message::Settings(SettingsMsg::ThemePref(t))
                        })
                        .width(Length::Fill),
                    ]
                    .spacing(4)
                    .width(Length::Fill),
                ],
                row![
                    column![
                        text("VM 目录（改动后须重启守护进程）").size(12),
                        text_input("/zroot/bhyvemgr", &cfg.vm_path)
                            .on_input(|value| Message::Settings(SettingsMsg::VmPath(value)))
                            .padding(6),
                    ]
                    .spacing(4)
                    .width(Length::Fill),
                ],
                row![
                    column![
                        text("Cloud/VM 镜像缓存目录").size(12),
                        text_input("/home/user/.bhyvemgr", &cfg.cloudvm_images_path)
                            .on_input(|s| Message::Settings(SettingsMsg::ImagesPath(s)))
                            .padding(6),
                    ]
                    .spacing(4)
                    .width(Length::Fill),
                ]
                .spacing(10),
                checkbox("启用 ZFS 后端与快照支持", cfg.use_zfs)
                    .on_toggle(|b| Message::Settings(SettingsMsg::UseZfs(b))),
                checkbox("使用 Breeze 自绘标题栏（重开应用后生效）", cfg.breeze_csd)
                    .on_toggle(|b| Message::Settings(SettingsMsg::BreezeCsd(b))),
                text(if system_theme == dark_light::Mode::Unspecified {
                    "未检测到系统配色，随系统时使用浅色"
                } else {
                    ""
                })
                .size(12),
                row![
                    column![
                        text("ZFS Pool").size(12),
                        text_input("zroot", &cfg.zfs_zpool)
                            .on_input(|s| Message::Settings(SettingsMsg::ZfsPool(s)))
                            .padding(6),
                    ]
                    .spacing(4)
                    .width(Length::Fill),
                    column![
                        text("zfs create 参数").size(12),
                        text_input("-o compress=lz4", &cfg.zfs_create_options)
                            .on_input(|s| Message::Settings(SettingsMsg::ZfsOpts(s)))
                            .padding(6),
                    ]
                    .spacing(4)
                    .width(Length::Fill),
                ]
                .spacing(10),
                row![
                    checkbox("使用 dnsmasq DHCP/DNS", cfg.use_dnsmasq)
                        .on_toggle(|b| Message::Settings(SettingsMsg::UseDnsmasq(b))),
                    checkbox("启用 IPv6", cfg.use_ipv6)
                        .on_toggle(|b| Message::Settings(SettingsMsg::UseIpv6(b))),
                    checkbox("启用 PF/NAT", cfg.use_pf)
                        .on_toggle(|b| Message::Settings(SettingsMsg::UsePf(b))),
                ]
                .spacing(16)
                .wrap()
                .vertical_spacing(8),
                column![
                    text("xfreerdp3 附加参数").size(12),
                    text_input("", &cfg.xfreerdp_args)
                        .on_input(|s| Message::Settings(SettingsMsg::RdpArgs(s)))
                        .padding(6),
                ]
                .spacing(4),
            ]
            .spacing(10)
            .into()
        }
        SettingsSection::NetworkPf => column![
            row![
                column![
                    text("网桥接口 (Bridge)").size(12),
                    text_input("bhyve0", &cfg.bridge_interface)
                        .on_input(|s| Message::Settings(SettingsMsg::BridgeIf(s)))
                        .padding(6),
                ]
                .spacing(4)
                .width(Length::Fill),
                column![
                    text("IPv4 子网 (CIDR)").size(12),
                    text_input("10.0.0.0/24", &cfg.subnet)
                        .on_input(|s| Message::Settings(SettingsMsg::Subnet(s)))
                        .padding(6),
                ]
                .spacing(4)
                .width(Length::Fill),
            ]
            .spacing(10),
            column![
                text("IPv6 前缀 (/64)").size(12),
                row![
                    text_input("fd92:5e7a:bd00:1::", &cfg.ipv6_prefix)
                        .on_input(|s| Message::Settings(SettingsMsg::Ipv6Prefix(s)))
                        .padding(6),
                    button("生成前缀").on_press(Message::Settings(SettingsMsg::MakeIpv6Prefix))
                ]
                .spacing(8),
            ]
            .spacing(4),
            row![
                column![
                    text("NAT 外网出口接口").size(12),
                    text_input("em0 / igb0", &cfg.external_interface)
                        .on_input(|s| Message::Settings(SettingsMsg::ExtIf(s)))
                        .padding(6),
                ]
                .spacing(4)
                .width(Length::Fill),
                column![
                    text("外网 IPv4").size(12),
                    text_input("", &cfg.external_ipv4)
                        .on_input(|s| Message::Settings(SettingsMsg::ExtIp4(s)))
                        .padding(6),
                ]
                .spacing(4)
                .width(Length::Fill),
            ]
            .spacing(10),
        ]
        .spacing(10)
        .into(),
        SettingsSection::ToolPaths => {
            let mut col = column![].spacing(8);
            for (name, path, tool) in tool_paths(cfg) {
                let exists = checks.tools[tool as usize];
                col = col.push(
                    row![
                        text(name).size(12).width(Length::Fixed(100.0)),
                        text_input("", path)
                            .size(12)
                            .padding(5)
                            .on_input(move |value| Message::Settings(SettingsMsg::Tool(
                                tool, value
                            ))),
                        text(if exists {
                            "✓ 可用"
                        } else {
                            "✗ 未找到"
                        })
                        .size(12),
                    ]
                    .align_y(Alignment::Center)
                    .spacing(8),
                );
            }
            col.into()
        }
        SettingsSection::Diagnostics => {
            let socket = bhyvemgr_core::config::app_conf::BHYVEMGRD_SOCKET;
            column![
                text(format!("kern.osreldate：{osrel}")),
                text(format!("守护进程 root_mode：{}", checks.root_mode)),
                text(format!(
                    "套接字权限：{}",
                    checks.socket_mode.as_deref().unwrap_or("不可用")
                )),
                text(socket).font(iced::Font::MONOSPACE),
                text(if checks.in_group {
                    "当前进程属于 bhyvemgrd 组"
                } else {
                    "当前进程不属于 bhyvemgrd 组"
                }),
            ]
            .spacing(10)
            .into()
        }
    };

    container(
        column![
            row![
                text("全局应用设置").size(16).width(Length::Fill),
                button(text("关闭").size(12))
                    .padding([4, 10])
                    .style(theme::tool)
                    .on_press(Message::CloseModal),
            ]
            .align_y(Alignment::Center),
            row![
                nav,
                scrollable(container(body).padding(iced::Padding {
                    right: 16.0,
                    bottom: 12.0,
                    ..iced::Padding::ZERO
                }))
                .width(Length::Fill)
                .height(Length::Fixed(400.0)),
            ]
            .spacing(14),
            row![
                Space::new().width(Length::Fill),
                button(text("保存设置").size(12))
                    .padding([6, 16])
                    .style(theme::primary_tool)
                    .on_press(Message::Settings(SettingsMsg::Save)),
            ],
        ]
        .spacing(12),
    )
    .padding(20)
    .width(Length::Fixed(720.0))
    .style(theme::dialog)
    .into()
}
