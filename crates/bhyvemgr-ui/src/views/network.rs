use bhyvemgr_core::model::device::NetworkAttachment;
use iced::widget::{button, column, pick_list, row, text};
use iced::{Element, Length};

use crate::app::Message;

pub fn attachment_label(
    attachment: &NetworkAttachment,
    first: bool,
    default_bridge: &str,
) -> String {
    match attachment {
        NetworkAttachment::Auto if first && default_bridge.trim().is_empty() => {
            "跟随默认 · 未配置默认网桥".into()
        }
        NetworkAttachment::Auto if first => format!("跟随默认 · 桥接 {default_bridge}"),
        NetworkAttachment::Auto => "跟随默认 · 未托管 TAP（由宿主机管理）".into(),
        NetworkAttachment::Bridged(bridge) => format!("桥接 · {bridge}"),
        NetworkAttachment::Isolated => "独立 TAP · 不接入网桥".into(),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NetworkMode {
    Auto,
    Bridged,
    Isolated,
}

impl std::fmt::Display for NetworkMode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Auto => "跟随默认",
            Self::Bridged => "桥接",
            Self::Isolated => "独立 TAP",
        })
    }
}

pub fn attachment_picker<'a>(
    attachment: &NetworkAttachment,
    first: bool,
    default_bridge: &str,
    bridges: &[String],
    on_changed: impl Fn(NetworkAttachment) -> Message + Clone + 'a,
) -> Element<'a, Message> {
    let mode = match attachment {
        NetworkAttachment::Auto => NetworkMode::Auto,
        NetworkAttachment::Bridged(_) => NetworkMode::Bridged,
        NetworkAttachment::Isolated => NetworkMode::Isolated,
    };
    let mut options = bridges.to_vec();
    let selected_bridge = if let NetworkAttachment::Bridged(bridge) = attachment {
        if !bridge.is_empty() && !options.contains(bridge) {
            options.push(bridge.clone());
        }
        Some(bridge.clone())
    } else {
        None
    };
    let preferred = bridges
        .iter()
        .find(|bridge| bridge.as_str() == default_bridge)
        .or_else(|| bridges.first())
        .cloned()
        .unwrap_or_default();
    let change_mode = on_changed.clone();
    let mode_picker = pick_list(
        [
            NetworkMode::Auto,
            NetworkMode::Bridged,
            NetworkMode::Isolated,
        ],
        Some(mode),
        move |choice| {
            change_mode(match choice {
                NetworkMode::Auto => NetworkAttachment::Auto,
                NetworkMode::Bridged => NetworkAttachment::Bridged(preferred.clone()),
                NetworkMode::Isolated => NetworkAttachment::Isolated,
            })
        },
    )
    .width(Length::Fill)
    .text_size(13)
    .padding(6);
    let mut fields = column![
        row![
            text("网络连接模式").size(12).width(Length::Fill),
            button(text("刷新网桥").size(12))
                .on_press(Message::RefreshBridges)
                .style(crate::theme::tool),
        ],
        mode_picker
    ]
    .spacing(5);
    if mode == NetworkMode::Bridged {
        let invalid = selected_bridge
            .as_ref()
            .is_none_or(|bridge| !bridges.contains(bridge));
        fields = fields
            .push(text("目标网桥（宿主机现有网桥）").size(12))
            .push(
                pick_list(
                    options,
                    selected_bridge.filter(|bridge| !bridge.is_empty()),
                    move |value| on_changed(NetworkAttachment::Bridged(value)),
                )
                .placeholder("选择网桥")
                .width(Length::Fill)
                .text_size(13)
                .padding(6),
            );
        if bridges.is_empty() {
            fields = fields
                .push(text("宿主机没有可用网桥。请选择其他模式，或配置网桥后刷新。").size(12));
        } else if invalid {
            fields = fields.push(text("目标网桥不存在，请选择现有网桥或切换连接模式。").size(12));
        }
    }
    let help = match attachment {
        NetworkAttachment::Auto if first && default_bridge.trim().is_empty() => {
            "未配置默认网桥；第一张新建 TAP 不会自动加入网桥。".to_owned()
        }
        NetworkAttachment::Auto if first => {
            format!("第一张新建 TAP 自动接入默认网桥 {default_bridge}，其余 TAP 保持原状。")
        }
        NetworkAttachment::Auto => "此网卡的 TAP 由宿主机管理，默认模式不会修改其连接。".into(),
        NetworkAttachment::Bridged(bridge) if !bridge.is_empty() && bridges.contains(bridge) => {
            format!("保留 TAP 后端名称，启动时自动接入 {bridge}。")
        }
        NetworkAttachment::Bridged(_) => String::new(),
        NetworkAttachment::Isolated => "独立 TAP 不加入网桥，也不使用自动 NAT。".into(),
    };
    if !help.is_empty() {
        fields = fields.push(
            text(help)
                .size(12)
                .wrapping(iced::widget::text::Wrapping::WordOrGlyph),
        );
    }
    fields.into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_default_bridge_has_an_explicit_label() {
        assert_eq!(
            attachment_label(&NetworkAttachment::Auto, true, ""),
            "跟随默认 · 未配置默认网桥"
        );
    }
}
