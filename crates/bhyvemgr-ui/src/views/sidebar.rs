use bhyvemgr_core::model::vm::{VmSession, VmState};
use iced::widget::{Space, button, column, container, row, scrollable, text, text_input};
use iced::{Alignment, Element, Font, Length};

use crate::app::{App, FilterMode, Message};
use crate::{theme, widgets::Icon};

pub fn view_sidebar(app: &App) -> Element<'_, Message> {
    let running = app.vms.iter().filter(|vm| vm.state.is_running()).count();
    let filter = |caption, mode| {
        button(text(caption).size(12))
            .padding([5, 6])
            .width(Length::Fill)
            .style(if app.filter == mode {
                theme::selected
            } else {
                theme::tool
            })
            .on_press(Message::SetFilter(mode))
    };
    let filters = row![
        filter(format!("全部 {}", app.vms.len()), FilterMode::All),
        filter(format!("运行中 {running}"), FilterMode::Running),
        filter(
            format!("已关机 {}", app.vms.len() - running),
            FilterMode::Stopped
        ),
    ]
    .spacing(3);
    let search = text_input("搜索名称、系统或 IP", &app.search_query)
        .id("vm-search")
        .on_input(Message::SearchChanged)
        .padding([7, 9])
        .size(13);

    let mut list = column![].spacing(4);
    let filtered = app.filtered_vms();
    if filtered.is_empty() {
        let empty = if app.vms.is_empty() {
            "暂无虚拟机"
        } else {
            "无匹配的虚拟机"
        };
        list = list.push(container(text(empty).size(12)).padding(8));
    }
    for (group, is_running) in [("运行中", true), ("已关机", false)] {
        let rows: Vec<_> = filtered
            .iter()
            .copied()
            .filter(|vm| vm.state.is_running() == is_running)
            .collect();
        if rows.is_empty() {
            continue;
        }
        list = list.push(
            row![
                text(group).size(12).style(|t| text::Style {
                    color: Some(theme::tokens(t).text2)
                }),
                container(Space::new().width(Length::Fill).height(1)).style(theme::divider)
            ]
            .align_y(Alignment::Center)
            .spacing(8)
            .padding([6, 4]),
        );
        for vm in rows {
            list = list.push(vm_row(vm, app.selected_vm_id.as_deref() == Some(&vm.vm_id)));
        }
    }

    container(
        column![
            search,
            filters,
            scrollable(list).height(Length::Fill),
            button(text("↻  重新载入").size(12))
                .style(theme::tool)
                .on_press(Message::ReloadVms)
        ]
        .spacing(8),
    )
    .padding(8)
    .width(232)
    .height(Length::Fill)
    .style(theme::chrome)
    .into()
}

fn vm_row(vm: &VmSession, selected: bool) -> Element<'_, Message> {
    let detail = if vm.load_error.is_some() {
        "文件缺失或无法读取".to_owned()
    } else if vm.meta.ipaddress.is_empty() {
        vm.meta.system_version.clone()
    } else {
        format!("{} · {}", vm.meta.system_version, vm.meta.ipaddress)
    };
    button(
        row![
            Icon::Computer.view(18),
            column![
                row![
                    text(vm.display_name())
                        .size(13)
                        .width(Length::Fill)
                        .wrapping(text::Wrapping::WordOrGlyph),
                    state_dot(vm)
                ]
                .align_y(Alignment::Center),
                text(detail)
                    .size(12)
                    .width(Length::Fill)
                    .wrapping(text::Wrapping::WordOrGlyph)
                    .style(|t| text::Style {
                        color: Some(theme::tokens(t).text2)
                    }),
                row![
                    text(&vm.vm_id)
                        .size(11)
                        .width(Length::Fill)
                        .wrapping(text::Wrapping::WordOrGlyph)
                        .font(Font::MONOSPACE),
                    vm.legacy_id().then(|| container(text("需重命名").size(10))
                        .padding([2, 4])
                        .style(theme::warning)),
                ]
                .align_y(Alignment::Center)
                .spacing(5)
            ]
            .spacing(3)
            .width(Length::Fill),
        ]
        .spacing(8)
        .align_y(Alignment::Center),
    )
    .width(Length::Fill)
    .padding([6, 8])
    .style(if selected {
        theme::selected
    } else {
        theme::tool
    })
    .on_press(Message::SelectVm(vm.vm_id.clone()))
    .into()
}

pub fn state_dot(vm: &VmSession) -> Element<'_, Message> {
    let state = vm.state;
    let missing = vm.load_error.is_some();
    text("●")
        .size(11)
        .style(move |theme| {
            let tok = theme::tokens(theme);
            let color = if missing {
                tok.danger
            } else if state == VmState::Running {
                tok.ok
            } else if state.is_transition() {
                tok.warn
            } else if matches!(state, VmState::Exception | VmState::TripleFault) {
                tok.danger
            } else {
                tok.text2
            };
            text::Style { color: Some(color) }
        })
        .into()
}
