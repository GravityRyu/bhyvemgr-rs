use crate::{theme, widgets::checkbox};
use bhyvemgr_core::config::app_conf::AppConfig;
use bhyvemgr_core::model::device::{NetworkAttachment, StorageBackendType, StorageController};
use bhyvemgr_core::model::os_catalog::SystemType;
use bhyvemgr_core::model::vm::normalize_vm_names;
use iced::widget::{
    Space, button, column, container, pick_list, row, scrollable, text, text_input,
};
use iced::{Alignment, Element, Length};

use crate::app::Message;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WizardDiskMode {
    FromImage,
    NewDisk,
    NoDisk,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CloudInitMode {
    Minimal,
    Files,
    Skip,
}

#[derive(Debug, Clone)]
pub struct CreateWizardState {
    pub step: u8,
    pub raw_name: String,
    pub description: String,
    pub system_type: SystemType,
    pub system_version: String,
    pub disk_mode: WizardDiskMode,
    pub memory_mb: String,
    pub cpus: String,
    pub disk_controller: StorageController,
    pub disk_size_gb: String,
    pub storage: StorageBackendType,
    pub iso_path: String,
    pub framebuffer: bool,
    pub wait_vnc: bool,
    pub uefi_bootvars: bool,
    pub use_ipv6: bool,
    pub network_attachment: NetworkAttachment,
    pub image_url: String,
    pub image_file: String,
    pub checksum: String,
    pub progress: Option<(u64, Option<u64>)>,
    pub ci_dir: String,
    pub downloading: bool,
    pub ci_mode: CloudInitMode,
    pub ci_username: String,
    pub ci_ssh_key: String,
    pub ci_sudo: bool,
    pub ci_doas: bool,
    pub ci_static_ipv4: bool,
    pub ci_ipv4_cidr: String,
    pub ci_gw4: String,
    pub ci_dns4: String,
}

impl Default for CreateWizardState {
    fn default() -> Self {
        Self {
            step: 1,
            raw_name: "UPSTAR".into(),
            description: String::new(),
            system_type: SystemType::Bsd,
            system_version: "FreeBSD 15.x".into(),
            disk_mode: WizardDiskMode::NewDisk,
            memory_mb: "2048".into(),
            cpus: "2".into(),
            disk_controller: StorageController::Nvme,
            disk_size_gb: "32".into(),
            storage: StorageBackendType::ZfsSparseVolume,
            iso_path: String::new(),
            framebuffer: true,
            wait_vnc: false,
            uefi_bootvars: true,
            use_ipv6: false,
            network_attachment: NetworkAttachment::Auto,
            image_url: String::new(),
            image_file: String::new(),
            checksum: String::new(),
            progress: None,
            ci_dir: String::new(),
            downloading: false,
            ci_mode: CloudInitMode::Minimal,
            ci_username: "freebsd".into(),
            ci_ssh_key: String::new(),
            ci_sudo: true,
            ci_doas: false,
            ci_static_ipv4: false,
            ci_ipv4_cidr: "10.0.0.50/24".into(),
            ci_gw4: "10.0.0.1".into(),
            ci_dns4: "10.0.0.1".into(),
        }
    }
}

#[derive(Debug, Clone)]
pub enum WizardMsg {
    Next,
    Prev,
    RawName(String),
    Description(String),
    SystemType(SystemType),
    SystemVersion(String),
    DiskMode(WizardDiskMode),
    MemoryMb(String),
    Cpus(String),
    DiskController(StorageController),
    DiskSizeGb(String),
    Storage(StorageBackendType),
    IsoPath(String),
    Framebuffer(bool),
    WaitVnc(bool),
    UefiBootvars(bool),
    UseIpv6(bool),
    NetworkAttachment(NetworkAttachment),
    ImageUrl(String),
    ImageFile(String),
    Checksum(String),
    CiDirectory(String),
    CancelDownload,
    DownloadImage,
    CiMode(CloudInitMode),
    CiUsername(String),
    CiSshKey(String),
    CiSudo(bool),
    CiDoas(bool),
    CiStaticIpv4(bool),
    CiIpv4Cidr(String),
    CiGw4(String),
    CiDns4(String),
    Submit,
}

pub fn view_create_wizard<'a>(
    w: &'a CreateWizardState,
    cfg: &'a AppConfig,
    qemu: bool,
    busy: bool,
    bridges: &[String],
) -> Element<'a, Message> {
    let name_preview = match normalize_vm_names(&w.raw_name) {
        Ok((id, disp)) => format!(
            "显示名称: {disp}  ·  底层兼容 ID: {id}  ·  路径: {}/{id}",
            cfg.vm_path
        ),
        Err(e) => format!("名称提示: {e}"),
    };

    let step_pill = |n: u8, title: &'static str| {
        let active = w.step == n;
        container(text(format!("{n}. {title}")).size(12))
            .padding([5, 12])
            .style(if active {
                theme::current_step
            } else {
                theme::card
            })
    };

    let header = row![
        text("新建虚拟机向导").size(17),
        Space::new().width(Length::Fill),
        button(text("取消").size(12))
            .padding([4, 10])
            .style(theme::tool)
            .on_press(Message::CloseModal),
    ]
    .align_y(Alignment::Center);

    let steps = row![
        step_pill(1, "系统与名称"),
        text("→").size(12),
        step_pill(2, "硬件与存储"),
        text("→").size(12),
        step_pill(3, "镜像与 Cloud-Init"),
    ]
    .spacing(8)
    .align_y(Alignment::Center);

    let body: Element<'_, Message> = match w.step {
        1 => {
            let versions: Vec<String> = w
                .system_type
                .versions()
                .iter()
                .map(|s| s.to_string())
                .collect();
            let mode_btn = |mode: WizardDiskMode, title: &'static str, desc: &'static str| {
                let b = button(column![text(title).size(13), text(desc).size(11)].spacing(4))
                    .width(Length::Fill)
                    .padding(10)
                    .on_press(Message::Wizard(WizardMsg::DiskMode(mode)));
                if w.disk_mode == mode {
                    b.style(theme::primary_tool)
                } else {
                    b.style(theme::tool)
                }
            };
            column![
                column![
                    text("虚拟机名称 (英文，自动显示为大写)").size(12),
                    text_input("e.g. UPSTAR", &w.raw_name)
                        .on_input(|s| Message::Wizard(WizardMsg::RawName(s)))
                        .padding(7)
                        .size(13),
                    text(name_preview).size(11),
                ]
                .spacing(4),
                row![
                    column![
                        text("系统类型").size(12),
                        pick_list(SystemType::ALL, Some(w.system_type), |t| {
                            Message::Wizard(WizardMsg::SystemType(t))
                        })
                        .width(Length::Fill),
                    ]
                    .spacing(4)
                    .width(Length::Fill),
                    column![
                        text("系统版本").size(12),
                        pick_list(versions, Some(w.system_version.clone()), |v| {
                            Message::Wizard(WizardMsg::SystemVersion(v))
                        })
                        .width(Length::Fill),
                    ]
                    .spacing(4)
                    .width(Length::Fill),
                ]
                .spacing(10),
                column![
                    text("备注描述 (英文)").size(12),
                    text_input("Optional description...", &w.description)
                        .on_input(|s| Message::Wizard(WizardMsg::Description(s)))
                        .padding(7)
                        .size(13),
                ]
                .spacing(4),
                text("磁盘创建方式").size(12),
                row![
                    mode_btn(
                        WizardDiskMode::NewDisk,
                        "新建空白虚拟盘",
                        "配合 ISO 安装系统"
                    ),
                    mode_btn(
                        WizardDiskMode::FromImage,
                        "从 Cloud/VM 镜像",
                        "支持 .raw/.qcow2/.xz"
                    ),
                    mode_btn(WizardDiskMode::NoDisk, "暂不添加磁盘", "稍后在设备页配置"),
                ]
                .spacing(8),
            ]
            .spacing(12)
            .into()
        }
        2 => {
            let ctrls = [
                StorageController::Nvme,
                StorageController::VirtioBlk,
                StorageController::AhciHd,
            ];
            let disk_fields: Element<'_, Message> = if w.disk_mode == WizardDiskMode::NoDisk {
                text("暂不添加虚拟磁盘").size(12).into()
            } else {
                column![
                    row![
                        column![
                            text("磁盘控制器").size(12),
                            pick_list(ctrls, Some(w.disk_controller), |c| {
                                Message::Wizard(WizardMsg::DiskController(c))
                            })
                            .width(Length::Fill)
                            .text_size(13)
                            .padding(6),
                        ]
                        .spacing(4)
                        .width(Length::Fill),
                        column![
                            text("容量 (GiB)").size(12),
                            text_input("32", &w.disk_size_gb)
                                .on_input(|s| Message::Wizard(WizardMsg::DiskSizeGb(s)))
                                .padding(6)
                                .size(13),
                        ]
                        .spacing(4)
                        .width(Length::Fill),
                    ]
                    .spacing(10),
                    column![
                        text("存储类型").size(12),
                        if cfg.use_zfs && w.disk_mode == WizardDiskMode::NewDisk {
                            let backends = [
                                StorageBackendType::ImageFile,
                                StorageBackendType::ZfsSparseVolume,
                                StorageBackendType::ZfsVolume,
                            ];
                            Element::from(
                                pick_list(backends, Some(w.storage), |value| {
                                    Message::Wizard(WizardMsg::Storage(value))
                                })
                                .width(Length::Fill)
                                .text_size(13)
                                .padding(6),
                            )
                        } else {
                            Element::from(text("Raw 镜像文件").size(13))
                        },
                    ]
                    .spacing(4),
                ]
                .spacing(10)
                .into()
            };
            column![
                row![
                    column![
                        text("内存 (MiB)").size(12),
                        text_input("2048", &w.memory_mb)
                            .on_input(|s| Message::Wizard(WizardMsg::MemoryMb(s)))
                            .padding(6)
                            .size(13),
                    ]
                    .spacing(4)
                    .width(Length::Fill),
                    column![
                        text("vCPU 核数").size(12),
                        text_input("2", &w.cpus)
                            .on_input(|s| Message::Wizard(WizardMsg::Cpus(s)))
                            .padding(6)
                            .size(13),
                    ]
                    .spacing(4)
                    .width(Length::Fill),
                ]
                .spacing(10),
                disk_fields,
                crate::views::network::attachment_picker(
                    &w.network_attachment,
                    true,
                    &cfg.bridge_interface,
                    bridges,
                    |attachment| Message::Wizard(WizardMsg::NetworkAttachment(attachment))
                ),
                column![
                    text("安装引导 ISO 路径（可选）").size(12),
                    text_input("/path/to/FreeBSD-15.0-disc1.iso", &w.iso_path)
                        .on_input(|s| Message::Wizard(WizardMsg::IsoPath(s)))
                        .padding(6)
                        .size(13),
                ]
                .spacing(4),
                cfg!(target_arch = "x86_64").then(|| row![
                    checkbox("启用 Framebuffer / VNC", w.framebuffer)
                        .width(Length::Fill)
                        .on_toggle(|b| Message::Wizard(WizardMsg::Framebuffer(b))),
                    checkbox("等待 VNC 连接后启动", w.wait_vnc)
                        .width(Length::Fill)
                        .on_toggle(|b| Message::Wizard(WizardMsg::WaitVnc(b))),
                ]
                .spacing(10)),
                row![
                    checkbox("持久化 UEFI BootVars", w.uefi_bootvars)
                        .width(Length::Fill)
                        .on_toggle(|b| Message::Wizard(WizardMsg::UefiBootvars(b))),
                    checkbox("启用 IPv6", w.use_ipv6)
                        .width(Length::Fill)
                        .on_toggle(|b| Message::Wizard(WizardMsg::UseIpv6(b))),
                ]
                .spacing(10),
            ]
            .spacing(12)
            .into()
        }
        _ => {
            if w.disk_mode != WizardDiskMode::FromImage {
                let (id, display) = normalize_vm_names(&w.raw_name)
                    .unwrap_or_else(|e| (String::new(), format!("名称无效：{e}")));
                let target = if id.is_empty() {
                    "待确认有效名称".into()
                } else {
                    format!("{}/{id}", cfg.vm_path)
                };
                let storage = if w.disk_mode == WizardDiskMode::NoDisk {
                    "暂不添加".into()
                } else {
                    let backend = if cfg.use_zfs {
                        w.storage
                    } else {
                        StorageBackendType::ImageFile
                    };
                    format!(
                        "{} · {} · {} GiB",
                        w.disk_controller, backend, w.disk_size_gb
                    )
                };
                let detail = |label: &'static str, value: String| {
                    row![
                        text(label).size(12).width(100),
                        text(value)
                            .size(13)
                            .width(Length::Fill)
                            .wrapping(iced::widget::text::Wrapping::WordOrGlyph),
                    ]
                    .spacing(10)
                    .align_y(Alignment::Center)
                };
                container(
                    column![
                        text("确认虚拟机配置").size(15),
                        detail("显示名称", display),
                        detail(
                            "操作系统",
                            format!("{} · {}", w.system_type, w.system_version)
                        ),
                        detail(
                            "处理器",
                            format!("{} vCPU · 1 插槽 × {} 核 × 1 线程", w.cpus, w.cpus)
                        ),
                        detail("内存", format!("{} MiB", w.memory_mb)),
                        detail("磁盘", storage),
                        detail(
                            "网卡连接",
                            crate::views::network::attachment_label(
                                &w.network_attachment,
                                true,
                                &cfg.bridge_interface
                            )
                        ),
                        detail(
                            "引导 ISO",
                            if w.iso_path.trim().is_empty() {
                                "未选择".into()
                            } else {
                                w.iso_path.trim().to_owned()
                            }
                        ),
                        detail("目标目录", target),
                        text("确认后创建配置文件，并注册至 bhyvemgrd。").size(12),
                    ]
                    .spacing(10),
                )
                .padding(16)
                .width(Length::Fill)
                .style(theme::card)
                .into()
            } else {
                let ci_btn = |mode: CloudInitMode, label: &'static str| {
                    let b = button(text(label).size(12))
                        .padding([5, 12])
                        .on_press(Message::Wizard(WizardMsg::CiMode(mode)));
                    if w.ci_mode == mode {
                        b.style(theme::primary_tool)
                    } else {
                        b.style(theme::tool)
                    }
                };

                let mut col = column![
                    text(format!(
                        "网卡连接：{}",
                        crate::views::network::attachment_label(
                            &w.network_attachment,
                            true,
                            &cfg.bridge_interface
                        )
                    ))
                    .size(13),
                    column![
                        text("下载 Cloud/VM 镜像 URL (支持 .raw/.qcow2/.xz)").size(12),
                        row![
                            text_input("https://...", &w.image_url)
                                .on_input(|s| Message::Wizard(WizardMsg::ImageUrl(s)))
                                .padding(7),
                            button(
                                text(if w.downloading {
                                    "下载中..."
                                } else {
                                    "下载并转换"
                                })
                                .size(12)
                            )
                            .padding([7, 12])
                            .style(theme::tool)
                            .on_press_maybe(
                                (!w.downloading)
                                    .then_some(Message::Wizard(WizardMsg::DownloadImage))
                            ),
                            w.downloading.then(|| button("取消下载")
                                .on_press(Message::Wizard(WizardMsg::CancelDownload))),
                        ]
                        .spacing(8),
                    ]
                    .spacing(4),
                    text_input("可选 SHA-256（64 位十六进制）", &w.checksum)
                        .on_input(|s| Message::Wizard(WizardMsg::Checksum(s)))
                        .padding(6),
                    (!qemu).then(
                        || text("缺少 qemu-tools；可使用 Raw 镜像，QCOW2 转换不可用。").size(12)
                    ),
                    w.progress.map(|(bytes, total)| {
                        let mib = bytes as f64 / 1048576.0;
                        text(match total {
                            Some(n) if n > 0 => {
                                format!("{mib:.1} / {:.1} MiB", n as f64 / 1048576.0)
                            }
                            _ => format!("已下载 {mib:.1} MiB"),
                        })
                        .size(12)
                    }),
                    column![
                        text("本地已转换镜像路径 (.raw/.img)").size(12),
                        text_input("/home/user/.bhyvemgr/image.raw", &w.image_file)
                            .on_input(|s| Message::Wizard(WizardMsg::ImageFile(s)))
                            .padding(7),
                    ]
                    .spacing(4),
                    row![
                        ci_btn(CloudInitMode::Minimal, "极简 Cloud-Init"),
                        ci_btn(CloudInitMode::Files, "自定义文件"),
                        ci_btn(CloudInitMode::Skip, "跳过"),
                    ]
                    .spacing(8),
                ]
                .spacing(10);

                if w.ci_mode == CloudInitMode::Minimal {
                    col = col
                        .push(
                            row![
                                column![
                                    text("默认用户名").size(12),
                                    text_input("freebsd", &w.ci_username)
                                        .on_input(|s| Message::Wizard(WizardMsg::CiUsername(s)))
                                        .padding(6),
                                ]
                                .spacing(4)
                                .width(Length::Fill),
                                column![
                                    text("特权配置").size(12),
                                    row![
                                        checkbox("sudo", w.ci_sudo)
                                            .on_toggle(|b| Message::Wizard(WizardMsg::CiSudo(b))),
                                        checkbox("doas", w.ci_doas)
                                            .on_toggle(|b| Message::Wizard(WizardMsg::CiDoas(b))),
                                    ]
                                    .spacing(12),
                                ]
                                .spacing(6),
                            ]
                            .spacing(10),
                        )
                        .push(
                            column![
                                text("SSH 公钥").size(12),
                                text_input("ssh-ed25519 AAAA...", &w.ci_ssh_key)
                                    .on_input(|s| Message::Wizard(WizardMsg::CiSshKey(s)))
                                    .padding(6),
                            ]
                            .spacing(4),
                        )
                        .push(
                            checkbox("使用静态 IPv4", w.ci_static_ipv4)
                                .on_toggle(|b| Message::Wizard(WizardMsg::CiStaticIpv4(b))),
                        );

                    if w.ci_static_ipv4 {
                        col = col.push(
                            row![
                                text_input("10.0.0.50/24", &w.ci_ipv4_cidr)
                                    .on_input(|s| Message::Wizard(WizardMsg::CiIpv4Cidr(s)))
                                    .padding(6),
                                text_input("Gateway", &w.ci_gw4)
                                    .on_input(|s| Message::Wizard(WizardMsg::CiGw4(s)))
                                    .padding(6),
                                text_input("DNS", &w.ci_dns4)
                                    .on_input(|s| Message::Wizard(WizardMsg::CiDns4(s)))
                                    .padding(6),
                            ]
                            .spacing(8),
                        );
                    }
                }
                if w.ci_mode == CloudInitMode::Files {
                    col = col
                        .push(
                            text("请选择包含 meta-data、user-data、network-config 的目录").size(12),
                        )
                        .push(
                            text_input("/path/to/cloud-data", &w.ci_dir)
                                .on_input(|s| Message::Wizard(WizardMsg::CiDirectory(s)))
                                .padding(6),
                        );
                }
                col.into()
            }
        }
    };

    let footer = row![
        if w.step > 1 {
            Element::from(
                button(text("上一步").size(12))
                    .padding([6, 14])
                    .style(theme::tool)
                    .on_press(Message::Wizard(WizardMsg::Prev)),
            )
        } else {
            Element::from(Space::new().width(64))
        },
        Space::new().width(Length::Fill),
        if w.step < 3 {
            button(text("下一步").size(12))
                .padding([6, 16])
                .style(theme::primary_tool)
                .on_press(Message::Wizard(WizardMsg::Next))
        } else {
            button(text("确认创建").size(12))
                .padding([6, 16])
                .style(theme::primary_tool)
                .on_press_maybe(
                    (!w.downloading && !busy).then_some(Message::Wizard(WizardMsg::Submit)),
                )
        },
    ]
    .align_y(Alignment::Center);

    container(
        column![
            header,
            steps,
            scrollable(container(body).padding(iced::Padding {
                right: 16.0,
                ..iced::Padding::ZERO
            }))
            .height(Length::Fixed(370.0)),
            footer,
        ]
        .spacing(14),
    )
    .padding(20)
    .width(Length::Fixed(640.0))
    .style(theme::dialog)
    .into()
}
