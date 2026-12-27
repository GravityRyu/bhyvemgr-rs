use bhyvemgr_core::model::vm::VmSession;
use iced::widget::{button, column, container, row, scrollable, text, text_input};
use iced::{Alignment, Element, Length};

use crate::app::Message;
use crate::theme;

pub fn view_snapshots<'a>(
    vm: &'a VmSession,
    suffix_input: &'a str,
    ready: bool,
) -> Element<'a, Message> {
    if vm.legacy_id() {
        return container(text("此 VM 使用旧式 ID。请先重命名，再管理快照。").size(13))
            .padding(theme::PAGE_PADDING)
            .into();
    }
    let Some(dataset) = vm.dataset.as_deref() else {
        return container(text("虚拟机目录未挂载为独立的 ZFS 数据集。").size(13))
            .padding(theme::PAGE_PADDING)
            .into();
    };

    let running = vm.state.is_running();

    let create_bar = container(
        column![
            text(format!("ZFS 数据集：{dataset}"))
                .size(12)
                .font(iced::Font::MONOSPACE),
            row![
                text_input("快照后缀（如 pre-upgrade）", suffix_input)
                    .on_input(Message::SnapshotSuffixChanged)
                    .padding(7)
                    .size(13),
                button(text("+ 创建快照").size(12))
                    .padding([7, 14])
                    .style(theme::primary_tool)
                    .on_press_maybe(ready.then_some(Message::CreateSnapshot)),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
        ]
        .spacing(8),
    )
    .padding(14)
    .width(Length::Fill)
    .style(theme::card);

    let mut list = column![].spacing(6);
    if vm.snapshots.is_empty() {
        list = list.push(
            container(text("暂无 ZFS 快照").size(13))
                .padding(16)
                .width(Length::Fill),
        );
    } else {
        for snap in &vm.snapshots {
            let name = snap.full_name.clone();
            let rollback_btn = button(text("回滚").size(12))
                .padding([4, 10])
                .style(theme::tool);
            let rollback_btn = if ready && !running {
                rollback_btn.on_press(Message::RollbackSnapshot(name.clone()))
            } else {
                rollback_btn
            };

            list = list.push(
                container(
                    row![
                        column![
                            text(snap.full_name.clone())
                                .font(iced::Font::MONOSPACE)
                                .size(13)
                                .wrapping(iced::widget::text::Wrapping::WordOrGlyph),
                            text(format!(
                                "{} · 占用 {} · 引用 {}",
                                snap.creation, snap.used, snap.referenced
                            ))
                            .size(12),
                        ]
                        .spacing(4)
                        .width(Length::Fill),
                        rollback_btn,
                        button(text("删除").size(12))
                            .padding([4, 10])
                            .style(theme::danger)
                            .on_press_maybe(ready.then_some(Message::DeleteSnapshot(name))),
                    ]
                    .spacing(8)
                    .align_y(Alignment::Center),
                )
                .padding(10)
                .width(Length::Fill)
                .style(theme::card),
            );
        }
    }

    column![
        vm.uses_zvol().then(|| container(
            text("ZVOL 磁盘不会随 VM 数据集回滚；回滚只影响配置和文件磁盘。").size(12)
        )
        .padding(8)
        .style(theme::warning)),
        create_bar,
        if running {
            text("提示：虚拟机运行中已锁定回滚操作，请先关机后再回滚快照。").size(12)
        } else {
            text("").size(1)
        },
        scrollable(list).height(Length::Fill),
    ]
    .spacing(10)
    .padding(theme::PAGE_PADDING)
    .height(Length::Fill)
    .into()
}
