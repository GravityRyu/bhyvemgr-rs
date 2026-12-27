use bhyvemgr_core::config::{
    app_conf::AppConfig,
    pf_rules::{PfFilterRule, PfRedirectRule, valid_interface},
};
use bhyvemgr_core::model::vm::{VmSession, VmState};
use iced::widget::{button, column, container, pick_list, row, scrollable, text, text_input};
use iced::{Alignment, Element, Font, Length};

use crate::{app::Message, theme, widgets::checkbox};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RuleList {
    Inbound,
    Outbound,
    Redirect,
}

#[derive(Debug, Clone, Copy)]
pub enum Field {
    Interface,
    Family,
    Protocol,
    Host,
    Port,
    TargetPort,
    External,
}

#[derive(Debug, Clone)]
pub struct RuleEditor {
    pub interface: String,
    pub family: String,
    pub protocol: String,
    pub host: String,
    pub port: String,
    pub target: String,
}

impl Default for RuleEditor {
    fn default() -> Self {
        Self {
            interface: String::new(),
            family: "inet".into(),
            protocol: "tcp".into(),
            host: "any".into(),
            port: "22".into(),
            target: "22".into(),
        }
    }
}

impl RuleEditor {
    pub fn filter(&self) -> PfFilterRule {
        PfFilterRule {
            af: self.family.clone(),
            proto: self.protocol.clone(),
            iface: self.interface.clone(),
            host: self.host.clone(),
            port: self.port.clone(),
        }
    }
    pub fn redirect(&self) -> PfRedirectRule {
        PfRedirectRule {
            af: self.family.clone(),
            proto: self.protocol.clone(),
            src: self.host.clone(),
            host_port: self.port.clone(),
            vm_port: self.target.clone(),
        }
    }
}

pub fn view_firewall<'a>(
    vm: &'a VmSession,
    cfg: &'a AppConfig,
    editor: &'a RuleEditor,
    ready: bool,
) -> Element<'a, Message> {
    if vm.legacy_id() || vm.meta.ipaddress.parse::<std::net::Ipv4Addr>().is_err() {
        let hint = if vm.legacy_id() {
            "旧式 ID 不支持 PF。请先重命名。"
        } else {
            "请先在概览页为虚拟机设置有效 IPv4 地址。"
        };
        return container(text(hint).size(13)).padding(20).into();
    }
    let external = vm.pf_rules.external(&cfg.external_interface);
    let enabled = ready && !vm.state.is_transition();
    let interface = |value| {
        text_input("bhyve0", value)
            .on_input(|s| Message::EditPfField(Field::Interface, s))
            .size(12)
            .padding(5)
    };
    let editor_view = column![
        row![
            checkbox("启用 NAT", vm.meta.nat)
                .on_toggle_maybe(enabled.then_some(Message::MetaNatToggled)),
            checkbox("启用规则", vm.meta.pf)
                .on_toggle_maybe(enabled.then_some(Message::MetaPfToggled)),
            text_input("外网接口", external)
                .on_input_maybe(enabled.then_some(|s| Message::EditPfField(Field::External, s)))
                .size(12)
                .padding(5),
        ]
        .spacing(8)
        .align_y(Alignment::Center),
        row![
            pick_list(
                ["inet".to_string(), "inet6".to_string()],
                Some(editor.family.clone()),
                |s| Message::EditPfField(Field::Family, s)
            )
            .text_size(12)
            .padding(5),
            pick_list(
                ["tcp".to_string(), "udp".to_string()],
                Some(editor.protocol.clone()),
                |s| Message::EditPfField(Field::Protocol, s)
            )
            .text_size(12)
            .padding(5),
            interface(&editor.interface),
        ]
        .spacing(6),
        row![
            text_input("地址/CIDR 或 any", &editor.host)
                .on_input(|s| Message::EditPfField(Field::Host, s))
                .size(12)
                .padding(5),
            text_input("端口", &editor.port)
                .on_input(|s| Message::EditPfField(Field::Port, s))
                .size(12)
                .padding(5),
            text_input("VM 端口", &editor.target)
                .on_input(|s| Message::EditPfField(Field::TargetPort, s))
                .size(12)
                .padding(5),
        ]
        .spacing(6),
        row![
            action("加到入站", enabled, Message::AddPfRule(RuleList::Inbound)),
            action("加到出站", enabled, Message::AddPfRule(RuleList::Outbound)),
            action(
                "添加转发",
                enabled && valid_interface(external),
                Message::AddPfRule(RuleList::Redirect)
            ),
        ]
        .spacing(6),
        row![
            action(
                "SSH 2222",
                enabled && valid_interface(external),
                Message::AddPfRedirect("2222".into(), "22".into())
            ),
            action(
                "RDP 3389",
                enabled && valid_interface(external),
                Message::AddPfRedirect("3389".into(), "3389".into())
            ),
            action(
                "HTTP 8080",
                enabled && valid_interface(external),
                Message::AddPfRedirect("8080".into(), "80".into())
            ),
        ]
        .spacing(6),
    ]
    .spacing(9);
    let mut tables = column![
        container(editor_view)
            .padding(12)
            .width(Length::Fill)
            .style(theme::card)
    ]
    .spacing(12);
    for (list, name, rules) in [
        (RuleList::Inbound, "入站放行", &vm.pf_rules.inbound),
        (RuleList::Outbound, "出站放行", &vm.pf_rules.outbound),
    ] {
        tables = tables.push(text(format!("{name} · {}", rules.len())).size(13));
        for (index, rule) in rules.iter().enumerate() {
            tables = tables.push(
                row![
                    text(format!(
                        "{} {} {} {} {}",
                        rule.iface, rule.af, rule.proto, rule.host, rule.port
                    ))
                    .font(Font::MONOSPACE)
                    .wrapping(iced::widget::text::Wrapping::WordOrGlyph)
                    .size(12)
                    .width(Length::Fill),
                    action("移除", enabled, Message::RemovePfRule(list, index))
                ]
                .spacing(8)
                .align_y(Alignment::Center),
            );
        }
    }
    tables = tables.push(text(format!("端口转发 · {}", vm.pf_rules.redirect.len())).size(13));
    for (index, rule) in vm.pf_rules.redirect.iter().enumerate() {
        tables = tables.push(
            row![
                text(format!(
                    "{} {} {}  {} → {}",
                    rule.af, rule.proto, rule.src, rule.host_port, rule.vm_port
                ))
                .font(Font::MONOSPACE)
                .wrapping(iced::widget::text::Wrapping::WordOrGlyph)
                .size(12)
                .width(Length::Fill),
                action(
                    "移除",
                    enabled,
                    Message::RemovePfRule(RuleList::Redirect, index)
                )
            ]
            .spacing(8)
            .align_y(Alignment::Center),
        );
    }
    let preview = vm.pf_rules.render_preview(
        external,
        vm.meta.nat,
        vm.meta.pf,
        &vm.meta.ipaddress,
        &vm.meta.ip6address,
    );
    let body = column![
        tables,
        container(
            column![
                text("原始规则预览").size(13),
                text(preview)
                    .font(Font::MONOSPACE)
                    .size(12)
                    .wrapping(iced::widget::text::Wrapping::WordOrGlyph)
                    .width(Length::Fill),
            ]
            .spacing(8)
        )
        .padding(12)
        .width(Length::Fill)
        .style(theme::card),
    ]
    .spacing(12);
    column![
        scrollable(body.padding(iced::Padding {
            right: 16.0,
            ..iced::Padding::ZERO
        }))
        .height(Length::Fill),
        row![
            action("保存", enabled, Message::SavePf(false)),
            (vm.state == VmState::Running).then(|| action(
                "保存并重载",
                enabled,
                Message::SavePf(true)
            )),
        ]
        .spacing(6)
    ]
    .padding(theme::PAGE_PADDING)
    .spacing(6)
    .height(Length::Fill)
    .into()
}

fn action(
    label: &'static str,
    enabled: bool,
    message: Message,
) -> iced::widget::Button<'static, Message> {
    button(text(label).size(12))
        .padding([6, 10])
        .style(theme::tool)
        .on_press_maybe(enabled.then_some(message))
}
