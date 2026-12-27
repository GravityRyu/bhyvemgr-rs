use bhyvemgr_core::model::vm::{VmSession, VmState};
use iced::widget::{Row, button, column, container, row, text};
use iced::{Alignment, Element, Font, Length};

use crate::app::{App, Message};
use crate::theme;
use crate::views::sidebar::state_dot;
use crate::widgets::{Icon, tool_button};

pub fn vm_actions(app: &App) -> Row<'_, Message> {
    let mut actions = row![].spacing(4).align_y(Alignment::Center);
    let vm = app.current_vm();
    let active = vm.is_some_and(|vm| app.can_command(vm));
    let running = vm.is_some_and(|vm| vm.state == VmState::Running);
    let valid = vm.is_some_and(|vm| vm.load_error.is_none());
    let stopped = vm.is_some_and(|vm| !vm.state.is_running());
    actions = actions
        .push(tool_button(
            Icon::Start,
            "启动",
            active && valid && stopped,
            Message::StartVm,
            true,
        ))
        .push(tool_button(
            Icon::Stop,
            "关机",
            active && valid && running,
            Message::StopVm(false),
            false,
        ))
        .push(tool_button(
            Icon::Power,
            "强制关机",
            vm.is_some_and(|vm| app.can_force(vm)),
            Message::OpenForceConfirm,
            false,
        ));
    actions = actions.push(tool_button(
        Icon::Computer,
        "VNC",
        running && app.tools.vnc && vm.is_some_and(VmSession::has_display),
        Message::LaunchVnc,
        false,
    ));
    if vm.is_some_and(|vm| vm.meta.rdp) {
        actions = actions.push(tool_button(
            Icon::Computer,
            "RDP",
            running && app.tools.rdp,
            Message::OpenRdpModal,
            false,
        ));
    }
    let serial = vm.and_then(VmSession::serial_command);
    let copy = serial.is_some();
    actions.push(tool_button(
        Icon::Copy,
        "复制串口",
        copy,
        Message::CopyText("串口命令".into(), serial.unwrap_or_default()),
        false,
    ))
}

pub fn view_header(vm: &VmSession, commands_enabled: bool) -> Element<'_, Message> {
    let status = vm
        .pid
        .map(|pid| format!("{} · PID {pid}", vm.state.label_zh()))
        .unwrap_or_else(|| vm.state.label_zh().to_owned());
    let title = column![
        row![
            text(vm.display_name())
                .size(18)
                .width(Length::Fill)
                .wrapping(text::Wrapping::WordOrGlyph),
            vm.legacy_id().then(|| container(text("需重命名").size(11))
                .style(theme::warning)
                .padding([3, 6])),
        ]
        .spacing(8)
        .align_y(Alignment::Center),
        row![state_dot(vm), text(status).size(12),].spacing(6),
        text(&vm.meta.system_version)
            .size(12)
            .width(Length::Fill)
            .wrapping(text::Wrapping::WordOrGlyph),
        text(&vm.vm_id)
            .width(Length::Fill)
            .wrapping(text::Wrapping::WordOrGlyph)
            .font(Font::MONOSPACE)
            .size(12)
            .style(|t| text::Style {
                color: Some(theme::tokens(t).text2)
            }),
    ]
    .spacing(4)
    .width(Length::Fill);
    let inactive = commands_enabled && !vm.state.is_running();
    let actions = if vm.load_error.is_some() {
        row![
            button("从列表移除")
                .style(theme::tool)
                .on_press_maybe(inactive.then_some(Message::RemoveMissing))
        ]
    } else {
        row![
            button("重命名")
                .style(theme::tool)
                .on_press_maybe(inactive.then_some(Message::OpenRenameModal)),
            tool_button(
                Icon::Force,
                "删除",
                inactive && !vm.legacy_id(),
                Message::OpenDeleteConfirm,
                false
            ),
        ]
    }
    .spacing(4);
    container(
        row![Icon::Computer.view(40), title, actions]
            .spacing(12)
            .align_y(Alignment::Center),
    )
    .padding(theme::PAGE_PADDING)
    .width(Length::Fill)
    .style(theme::section)
    .into()
}
