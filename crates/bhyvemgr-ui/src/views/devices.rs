use crate::{theme, widgets::checkbox};
use bhyvemgr_core::model::device::{BhyveDevice, DeviceKind, NetworkModel, StorageController};
use bhyvemgr_core::model::vm::VmSession;
use iced::widget::{
    Space, button, column, container, pick_list, row, scrollable, text, text_input,
};
use iced::{Alignment, Element, Length};

use crate::app::{DeviceFieldMsg, Message};
use crate::editor::DeviceInputs;

pub fn view_devices<'a>(
    vm: &'a VmSession,
    selected_idx: Option<usize>,
    inputs: Option<&DeviceInputs>,
    can_create_disk: bool,
    default_bridge: &str,
    bridges: &[String],
) -> Element<'a, Message> {
    let mut left_list = column![].spacing(6);
    for (idx, dev) in vm.bhyve.devices.iter().enumerate() {
        let is_sel = selected_idx == Some(idx);
        let item_content = column![
            row![
                text(dev.device_name()).size(13).width(Length::Fill),
                text(format!("pci {}", dev.pci()))
                    .font(iced::Font::MONOSPACE)
                    .size(11),
            ],
            text(dev.summary()).size(11),
        ]
        .spacing(2);
        let b = button(item_content)
            .width(Length::Fill)
            .padding([8, 10])
            .on_press(Message::SelectDevice(idx));
        left_list = left_list.push(if is_sel {
            b.style(theme::selected)
        } else {
            b.style(theme::tool)
        });
    }

    let left_panel = container(
        column![
            row![
                text(format!("PCI 设备 ({})", vm.bhyve.devices.len()))
                    .size(13)
                    .width(Length::Fill),
                button(text("+ 添加").size(12))
                    .padding([4, 10])
                    .style(theme::primary_tool)
                    .on_press(Message::OpenAddDeviceModal),
            ]
            .align_y(Alignment::Center),
            scrollable(left_list.padding(iced::Padding {
                right: 16.0,
                ..iced::Padding::ZERO
            }))
            .height(Length::Fill),
        ]
        .spacing(10),
    )
    .padding(12)
    .width(Length::Fixed(204.0))
    .height(Length::Fill)
    .style(theme::section);

    let right_panel: Element<'_, Message> = if let Some(idx) =
        selected_idx.filter(|&i| i < vm.bhyve.devices.len())
    {
        let dev = &vm.bhyve.devices[idx];
        let input = |key, fallback: String| {
            inputs
                .and_then(|draft| draft.get(idx, key))
                .map_or(fallback, str::to_owned)
        };
        let mut form = column![
            row![
                column![
                    text(format!("编辑设备: {}", dev.kind().label_zh())).size(15),
                    text(format!("pci.{}.device={}", dev.pci(), dev.device_name())).size(12),
                ]
                .spacing(2)
                .width(Length::Fill),
                if !matches!(dev, BhyveDevice::Hostbridge { .. } | BhyveDevice::Lpc(_)) {
                    button(text("移除设备").size(12))
                        .padding([5, 10])
                        .style(theme::danger)
                        .on_press(Message::RemoveDevice(idx))
                } else {
                    button(text("核心总线").size(12))
                        .padding([5, 10])
                        .style(theme::tool)
                },
            ]
            .align_y(Alignment::Center),
            column![
                text("PCI Slot (bus.slot.func)").size(12),
                text_input("0.3.0", &input("PCI", dev.pci().to_string()))
                    .on_input(move |s| Message::EditDevice(idx, DeviceFieldMsg::PciSlot(s)))
                    .padding(6)
                    .size(13),
            ]
            .spacing(4),
        ]
        .spacing(10);

        let field = |label: &'static str, key: &'static str, value: String| {
            column![
                text(label).size(12),
                text_input("", &input(key, value))
                    .on_input(move |value| Message::EditDevice(
                        idx,
                        DeviceFieldMsg::Text(key, value)
                    ))
                    .size(13)
                    .padding(6)
            ]
            .spacing(4)
            .width(Length::Fill)
        };
        match dev {
            BhyveDevice::Storage(s) => {
                form = form
                    .push(
                        row![
                            column![
                                text("控制器").size(12),
                                pick_list(StorageController::ALL, Some(s.controller), move |c| {
                                    Message::EditDevice(idx, DeviceFieldMsg::StorageController(c))
                                })
                                .text_size(13)
                                .padding(6)
                                .width(Length::Fill),
                            ]
                            .spacing(4)
                            .width(Length::Fill),
                            column![
                                text("新建容量 (GiB)").size(12),
                                text_input("20", &input("容量", s.size_gb.to_string()))
                                    .on_input_maybe(can_create_disk.then_some(move |v| {
                                        Message::EditDevice(idx, DeviceFieldMsg::StorageSize(v))
                                    }))
                                    .padding(6)
                                    .size(13),
                            ]
                            .spacing(4)
                            .width(Length::Fixed(110.0)),
                        ]
                        .spacing(10),
                    )
                    .push(
                        column![
                            text("镜像路径 / ZVOL").size(12),
                            text_input("/dev/zvol/...", &s.path)
                                .on_input(move |v| Message::EditDevice(
                                    idx,
                                    DeviceFieldMsg::Path(v)
                                ))
                                .padding(6)
                                .size(13),
                        ]
                        .spacing(4),
                    )
                    .push(
                        row![
                            checkbox("nocache", s.nocache).on_toggle(move |v| Message::EditDevice(
                                idx,
                                DeviceFieldMsg::Flag("nocache", v)
                            )),
                            checkbox("nodelete", s.nodelete).on_toggle(move |v| {
                                Message::EditDevice(idx, DeviceFieldMsg::Flag("nodelete", v))
                            }),
                            checkbox("sync", s.sync).on_toggle(move |v| Message::EditDevice(
                                idx,
                                DeviceFieldMsg::Flag("sync", v)
                            )),
                            checkbox("direct", s.direct).on_toggle(move |v| Message::EditDevice(
                                idx,
                                DeviceFieldMsg::Flag("direct", v)
                            )),
                            checkbox("read-only", s.ro).on_toggle(move |v| Message::EditDevice(
                                idx,
                                DeviceFieldMsg::Flag("ro", v)
                            )),
                        ]
                        .spacing(14)
                        .wrap()
                        .vertical_spacing(8),
                    )
                    .push(
                        column![
                            text("序列号 (ser)").size(12),
                            text_input("", &s.ser)
                                .on_input(move |v| Message::EditDevice(
                                    idx,
                                    DeviceFieldMsg::Text("ser", v)
                                ))
                                .padding(6)
                                .size(13),
                        ]
                        .spacing(4),
                    );
                match s.controller {
                    StorageController::Nvme => {
                        form = form
                            .push(
                                row![
                                    field("队列数", "maxq", s.maxq.to_string()),
                                    field("队列深度", "qsz", s.qsz.to_string()),
                                    field("I/O 槽", "ioslots", s.ioslots.to_string())
                                ]
                                .spacing(8),
                            )
                            .push(
                                row![
                                    field("扇区", "sectsz", s.sectsz.to_string()),
                                    field("EUI-64（十进制）", "eui64", s.eui64.to_string())
                                ]
                                .spacing(8),
                            )
                            .push(
                                row![
                                    field("DSM", "dsm", s.dsm.clone()),
                                    field("RAM (MiB)", "ram", s.ram_mb.to_string())
                                ]
                                .spacing(8),
                            );
                    }
                    StorageController::AhciHd => {
                        form = form
                            .push(
                                row![
                                    field("扇区", "sectorsize", s.sectorsize.clone()),
                                    field("转速", "nmrr", s.nmrr.to_string())
                                ]
                                .spacing(8),
                            )
                            .push(
                                row![
                                    field("型号", "model", s.model.clone()),
                                    field("版本", "rev", s.rev.clone())
                                ]
                                .spacing(8),
                            );
                    }
                    _ => {}
                }
            }
            BhyveDevice::Network(n) => {
                let first = vm
                    .bhyve
                    .devices
                    .iter()
                    .position(|device| matches!(device, BhyveDevice::Network(_)))
                    == Some(idx);
                form = form
                    .push(crate::views::network::attachment_picker(
                        &n.attachment,
                        first,
                        default_bridge,
                        bridges,
                        move |attachment| {
                            Message::EditDevice(idx, DeviceFieldMsg::NetworkAttachment(attachment))
                        },
                    ))
                    .push(
                        row![
                            column![
                                text("网卡模型").size(12),
                                pick_list(NetworkModel::ALL, Some(n.model), move |m| {
                                    Message::EditDevice(idx, DeviceFieldMsg::NetworkModel(m))
                                })
                                .text_size(13)
                                .padding(6)
                                .width(Length::Fill),
                            ]
                            .spacing(4)
                            .width(Length::Fill),
                            column![
                                text("TAP 网络后端").size(12),
                                text_input("tap0", &n.backend)
                                    .on_input(move |v| Message::EditDevice(
                                        idx,
                                        DeviceFieldMsg::Text("backend", v)
                                    ))
                                    .padding(6)
                                    .size(13),
                            ]
                            .spacing(4)
                            .width(Length::Fill),
                        ]
                        .spacing(10),
                    )
                    .push(
                        row![
                            column![
                                text("MAC 地址").size(12),
                                text_input("58:9c:fc:...", &n.mac)
                                    .on_input(move |v| Message::EditDevice(
                                        idx,
                                        DeviceFieldMsg::Text("mac", v)
                                    ))
                                    .padding(6)
                                    .size(13),
                            ]
                            .spacing(4)
                            .width(Length::Fill),
                            column![
                                text("MTU").size(12),
                                text_input("1500", &input("mtu", n.mtu.to_string()))
                                    .on_input(move |v| Message::EditDevice(
                                        idx,
                                        DeviceFieldMsg::Text("mtu", v)
                                    ))
                                    .padding(6)
                                    .size(13),
                            ]
                            .spacing(4)
                            .width(Length::Fixed(110.0)),
                        ]
                        .spacing(10),
                    );
            }
            BhyveDevice::Display(d) => {
                let res_list = vec![
                    "640x480".to_string(),
                    "800x600".to_string(),
                    "1024x768".to_string(),
                    "1280x720".to_string(),
                    "1280x1024".to_string(),
                    "1366x768".to_string(),
                    "1440x900".to_string(),
                    "1600x900".to_string(),
                    "1920x1080".to_string(),
                    "2560x1440".to_string(),
                    "3840x2160".to_string(),
                ];
                let cur_res = format!("{}x{}", d.width, d.height);
                form = form
                    .push(
                        row![
                            column![
                                text("分辨率").size(12),
                                pick_list(res_list, Some(cur_res), move |r| {
                                    Message::EditDevice(idx, DeviceFieldMsg::Text("resolution", r))
                                })
                                .text_size(13)
                                .padding(6)
                                .width(Length::Fill),
                            ]
                            .spacing(4)
                            .width(Length::Fill),
                            column![
                                text("VNC 监听 (tcp / unix:)").size(12),
                                text_input("unix:/.../vnc.sock", &d.tcp)
                                    .on_input(move |v| Message::EditDevice(
                                        idx,
                                        DeviceFieldMsg::Text("tcp", v)
                                    ))
                                    .padding(6)
                                    .size(13),
                            ]
                            .spacing(4)
                            .width(Length::Fill),
                        ]
                        .spacing(10),
                    )
                    .push(
                        checkbox("等待 VNC 连接后再启动", d.wait_vnc).on_toggle(move |v| {
                            Message::EditDevice(idx, DeviceFieldMsg::Flag("wait", v))
                        }),
                    );
                form = form
                    .push(field("VGA", "vga", d.vga.clone()))
                    .push(
                        text_input("VNC 密码", &d.password)
                            .secure(true)
                            .on_input(move |value| {
                                Message::EditDevice(idx, DeviceFieldMsg::Text("password", value))
                            })
                            .padding(6),
                    )
                    .push(text("VNC 密码以明文保存在 bhyve_config.conf（权限 0640）。").size(11));
            }
            BhyveDevice::Lpc(l) => {
                form = form
                    .push(text("BootROM 和 BootVars 在「计算与固件」页设置。").size(12))
                    .push(field("COM1", "com1", l.com1.clone()))
                    .push(field("COM2", "com2", l.com2.clone()))
                    .push(field("COM3", "com3", l.com3.clone()))
                    .push(field("COM4", "com4", l.com4.clone()))
                    .push(field("固件配置 (fwcfg)", "fwcfg", l.fwcfg.clone()));
            }
            BhyveDevice::Console(c) => {
                form = form
                    .push(
                        column![
                            text("端口名称").size(12),
                            text_input("vtcon0", &c.name)
                                .on_input(move |v| Message::EditDevice(
                                    idx,
                                    DeviceFieldMsg::Text("name", v)
                                ))
                                .padding(6)
                                .size(13),
                        ]
                        .spacing(4),
                    )
                    .push(
                        column![
                            text("Socket 路径").size(12),
                            text_input("/.../vtcon/vtcon0.sock", &c.path)
                                .on_input(move |v| Message::EditDevice(
                                    idx,
                                    DeviceFieldMsg::Path(v)
                                ))
                                .padding(6)
                                .size(13),
                        ]
                        .spacing(4),
                    );
            }
            BhyveDevice::ShareFolder(s) => {
                form = form
                    .push(
                        column![
                            text("共享名 (sharename)").size(12),
                            text_input("workspace", &s.sharename)
                                .on_input(move |v| Message::EditDevice(
                                    idx,
                                    DeviceFieldMsg::Text("sharename", v)
                                ))
                                .padding(6)
                                .size(13),
                        ]
                        .spacing(4),
                    )
                    .push(
                        column![
                            text("宿主机目录").size(12),
                            text_input("/home/user/share", &s.path)
                                .on_input(move |v| Message::EditDevice(
                                    idx,
                                    DeviceFieldMsg::Path(v)
                                ))
                                .padding(6)
                                .size(13),
                        ]
                        .spacing(4),
                    )
                    .push(checkbox("只读 (read-only)", s.ro).on_toggle(move |v| {
                        Message::EditDevice(idx, DeviceFieldMsg::Flag("ro", v))
                    }));
            }
            BhyveDevice::Passthru(p) => {
                form = form.push(
                    column![
                        text("pptdev (bus/slot/func)").size(12),
                        text_input("1/0/0", &p.pptdev)
                            .on_input(move |v| Message::EditDevice(
                                idx,
                                DeviceFieldMsg::Text("pptdev", v)
                            ))
                            .padding(6)
                            .size(13),
                    ]
                    .spacing(4),
                );
            }
            BhyveDevice::Audio(a) => {
                form = form.push(
                    row![
                        column![
                            text("Play (/dev/dsp0)").size(12),
                            text_input("/dev/dsp0", &a.play)
                                .on_input(move |v| Message::EditDevice(
                                    idx,
                                    DeviceFieldMsg::Text("play", v)
                                ))
                                .padding(6)
                                .size(13),
                        ]
                        .spacing(4)
                        .width(Length::Fill),
                        column![
                            text("Rec (/dev/dsp0)").size(12),
                            text_input("/dev/dsp0", &a.rec)
                                .on_input(move |v| Message::EditDevice(
                                    idx,
                                    DeviceFieldMsg::Text("rec", v)
                                ))
                                .padding(6)
                                .size(13),
                        ]
                        .spacing(4)
                        .width(Length::Fill),
                    ]
                    .spacing(10),
                );
            }
            BhyveDevice::Input(i) => {
                form = form.push(
                    column![
                        text("事件设备路径").size(12),
                        text_input("/dev/input/event0", &i.path)
                            .on_input(move |v| Message::EditDevice(idx, DeviceFieldMsg::Path(v)))
                            .padding(6)
                            .size(13),
                    ]
                    .spacing(4),
                );
            }
            BhyveDevice::UsbXhci(u) => {
                form = form.push(
                    column![
                        text("USB 子设备").size(12),
                        text_input("tablet", &u.slot_device)
                            .on_input(move |v| Message::EditDevice(
                                idx,
                                DeviceFieldMsg::Text("slot_device", v)
                            ))
                            .padding(6)
                            .size(13),
                    ]
                    .spacing(4),
                );
            }
            BhyveDevice::Hostbridge { .. } | BhyveDevice::Rng { .. } => {
                form = form.push(text("该设备无需额外参数，仅占用指定 PCI 槽位。").size(12));
            }
        }

        container(
            column![
                scrollable(form.padding(iced::Padding {
                    right: 16.0,
                    ..iced::Padding::ZERO
                }))
                .height(Length::Fill),
                row![
                    Space::new().width(Length::Fill),
                    button(text("保存设备配置").size(12))
                        .padding([7, 16])
                        .style(theme::primary_tool)
                        .on_press(Message::SaveBhyveConfig),
                ],
            ]
            .spacing(8)
            .height(Length::Fill),
        )
        .padding(16)
        .width(Length::Fill)
        .height(Length::Fill)
        .style(theme::section)
        .into()
    } else {
        container(text("请从左侧选择一个设备进行配置，或点击「+ 添加」").size(13))
            .padding(24)
            .width(Length::Fill)
            .height(Length::Fill)
            .style(theme::section)
            .into()
    };

    container(
        row![left_panel, right_panel]
            .spacing(12)
            .height(Length::Fill),
    )
    .padding(theme::PAGE_PADDING)
    .into()
}

pub fn view_add_device_modal<'a>(vm: &VmSession) -> Element<'a, Message> {
    let mut grid = column![].spacing(8);
    for chunk in DeviceKind::ALL.chunks(3) {
        let mut r = row![].spacing(8);
        for kind in chunk {
            let k = *kind;
            let single = matches!(
                k,
                DeviceKind::Display
                    | DeviceKind::UsbXhci
                    | DeviceKind::Rng
                    | DeviceKind::Hostbridge
                    | DeviceKind::Lpc
            );
            let available = !(single && vm.bhyve.devices.iter().any(|device| device.kind() == k))
                && (cfg!(target_arch = "x86_64")
                    || !matches!(k, DeviceKind::Display | DeviceKind::Lpc));
            r = r.push(
                button(
                    column![
                        text(k.label_zh()).size(13),
                        text("自动分配空闲 PCI Slot").size(11),
                    ]
                    .spacing(3),
                )
                .width(Length::Fill)
                .padding(10)
                .style(theme::tool)
                .on_press_maybe(available.then_some(Message::ConfirmAddDevice(k))),
            );
        }
        grid = grid.push(r);
    }

    container(
        column![
            row![
                text("添加 PCI / 虚拟设备").size(16),
                Space::new().width(Length::Fill),
                button(text("关闭").size(12))
                    .padding([4, 10])
                    .style(theme::tool)
                    .on_press(Message::CloseModal),
            ]
            .align_y(Alignment::Center),
            scrollable(grid.padding(iced::Padding {
                right: 16.0,
                ..iced::Padding::ZERO
            }))
            .height(Length::Fixed(320.0)),
        ]
        .spacing(12),
    )
    .padding(18)
    .width(Length::Fixed(640.0))
    .style(theme::dialog)
    .into()
}
