use bhyvemgr_core::model::{os_catalog::SystemType, vm::VmSession};
use iced::widget::{
    Space, button, column, container, pick_list, row, scrollable, text, text_input,
};
use iced::{Alignment, Element, Font, Length, alignment};

use crate::app::Message;
use crate::theme;
use crate::widgets::{Icon, checkbox, tool_button};

pub fn view_overview<'a>(
    vm: &'a VmSession,
    read_only: bool,
    default_bridge: &str,
) -> Element<'a, Message> {
    let render_memory = vm.bhyve.get_global("memory.size");
    let cpu = vm.bhyve.get_global("cpus");
    let topology = ["sockets", "cores", "threads"]
        .map(|key| vm.bhyve.get_global(key))
        .join(" × ");
    let serial = vm.serial_command().unwrap_or_default();
    let display = vm.display_name();
    let statistic = |label, value| {
        column![
            text(label).size(12).style(|t| text::Style {
                color: Some(theme::tokens(t).text2)
            }),
            text(value).size(15),
        ]
        .spacing(4)
        .width(Length::Fill)
    };
    let summary = row![
        statistic("处理器", format!("{cpu} vCPU · {topology}")),
        statistic("内存", render_memory),
        statistic("网络后端", vm.network_backends().join(", ")),
    ]
    .spacing(14);

    let identity = column![
        section_title(
            "连接与标识",
            Some(
                tool_button(
                    Icon::Copy,
                    "查看配置",
                    true,
                    Message::OpenConfigPreview,
                    false
                )
                .into()
            )
        ),
        copy_value("显示名称", &display),
        copy_value("底层 ID", &vm.vm_id),
        copy_value("IPv4", &vm.meta.ipaddress),
        copy_value("IPv6", &vm.meta.ip6address),
        copy_value("UUID", &vm.meta.uuid),
        copy_value("串口命令", &serial),
    ]
    .spacing(10);
    let mut network = column![section_title("网卡连接", None)].spacing(6);
    for (index, nic) in vm
        .bhyve
        .devices
        .iter()
        .filter_map(|device| {
            if let bhyvemgr_core::model::device::BhyveDevice::Network(nic) = device {
                Some(nic)
            } else {
                None
            }
        })
        .enumerate()
    {
        network = network.push(
            text(format!(
                "{} · {}",
                nic.backend,
                crate::views::network::attachment_label(
                    &nic.attachment,
                    index == 0,
                    default_bridge
                )
            ))
            .size(13)
            .width(Length::Fill)
            .wrapping(iced::widget::text::Wrapping::WordOrGlyph),
        );
    }
    let versions: Vec<_> = vm
        .meta
        .system_type
        .versions()
        .iter()
        .map(|s| (*s).to_owned())
        .collect();
    let detail = if read_only {
        column![
            section_title("虚拟机信息 · 只读", None),
            text(if vm.meta.description.is_empty() {
                "无备注"
            } else {
                &vm.meta.description
            })
            .size(13),
        ]
        .spacing(10)
    } else {
        column![
            section_title("虚拟机信息", None),
            row![
                column![
                    text("系统类型").size(12),
                    pick_list(
                        SystemType::ALL,
                        Some(vm.meta.system_type),
                        Message::MetaTypeChanged
                    )
                    .width(Length::Fill)
                ]
                .spacing(4)
                .width(Length::Fill),
                column![
                    text("系统版本").size(12),
                    pick_list(
                        versions,
                        Some(vm.meta.system_version.clone()),
                        Message::MetaVersionChanged
                    )
                    .width(Length::Fill)
                ]
                .spacing(4)
                .width(Length::Fill),
            ]
            .spacing(20),
            text_input("备注（可使用中文）", &vm.meta.description)
                .on_input(Message::MetaDescriptionChanged)
                .padding(6)
                .size(13),
            row![
                text_input("IPv4 地址", &vm.meta.ipaddress)
                    .on_input(Message::MetaIp4Changed)
                    .padding(6),
                text_input("IPv6 地址", &vm.meta.ip6address)
                    .on_input(Message::MetaIp6Changed)
                    .padding(6),
            ]
            .spacing(20),
            row![
                checkbox("启用 RDP", vm.meta.rdp).on_toggle(Message::MetaRdpToggled),
                checkbox("启用 IPv6", vm.meta.ipv6).on_toggle(Message::MetaIpv6Toggled),
                Space::new().width(Length::Fill),
                button("保存")
                    .style(theme::primary_tool)
                    .on_press(Message::SaveVmMeta),
            ]
            .spacing(16)
            .align_y(Alignment::Center),
        ]
        .spacing(10)
    };
    scrollable(
        column![summary, network, identity, detail]
            .spacing(18)
            .padding(theme::PAGE_PADDING),
    )
    .height(Length::Fill)
    .into()
}

fn section_title<'a>(
    title: &'static str,
    action: Option<Element<'a, Message>>,
) -> Element<'a, Message> {
    row![
        text(title).size(13),
        container(Space::new().width(Length::Fill).height(1)).style(theme::divider),
        action,
    ]
    .spacing(10)
    .align_y(Alignment::Center)
    .into()
}

fn copy_value<'a>(label: &'static str, value: &str) -> Element<'a, Message> {
    row![
        text(label)
            .size(12)
            .width(72)
            .align_x(alignment::Horizontal::Left),
        text(if value.is_empty() {
            "—".to_owned()
        } else {
            value.to_owned()
        })
        .size(12)
        .font(Font::MONOSPACE)
        .wrapping(iced::widget::text::Wrapping::WordOrGlyph)
        .width(Length::Fill),
        tool_button(
            Icon::Copy,
            "复制",
            !value.is_empty(),
            Message::CopyText(label.into(), value.into()),
            false
        ),
    ]
    .align_y(Alignment::Center)
    .spacing(6)
    .into()
}
