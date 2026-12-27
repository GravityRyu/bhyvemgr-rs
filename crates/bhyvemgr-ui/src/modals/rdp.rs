use iced::widget::{Space, button, column, container, pick_list, row, text, text_input};
use iced::{Alignment, Element, Length};

use crate::app::Message;
use crate::theme;

#[derive(Debug, Clone)]
pub struct RdpModalState {
    pub username: String,
    pub password: String,
    pub resolution: String,
}

impl Default for RdpModalState {
    fn default() -> Self {
        Self {
            username: "Administrator".into(),
            password: String::new(),
            resolution: "1920x1080".into(),
        }
    }
}

pub fn view_rdp_modal<'a>(vm_name: &str, ip: &str, rdp: &'a RdpModalState) -> Element<'a, Message> {
    let res_list = vec![
        "1280x720".to_string(),
        "1600x900".to_string(),
        "1920x1080".to_string(),
        "2560x1440".to_string(),
    ];

    container(
        column![
            row![
                text("RDP 连接").size(16).width(Length::Fill),
                button(text("关闭").size(12))
                    .padding([4, 10])
                    .style(theme::tool)
                    .on_press(Message::CloseModal),
            ]
            .align_y(Alignment::Center),
            text(format!("{vm_name} ({ip})"))
                .size(13)
                .wrapping(iced::widget::text::Wrapping::WordOrGlyph)
                .width(Length::Fill),
            column![
                text("用户名").size(12),
                text_input("Administrator", &rdp.username)
                    .on_input(Message::RdpUserChanged)
                    .padding(6),
            ]
            .spacing(4),
            column![
                text("密码").size(12),
                text_input("Password", &rdp.password)
                    .secure(true)
                    .on_input(Message::RdpPassChanged)
                    .padding(6),
            ]
            .spacing(4),
            column![
                text("分辨率").size(12),
                pick_list(
                    res_list,
                    Some(rdp.resolution.clone()),
                    Message::RdpResChanged
                )
                .width(Length::Fill),
            ]
            .spacing(4),
            row![
                Space::new().width(Length::Fill),
                button(text("启动 xfreerdp3").size(12))
                    .padding([6, 16])
                    .style(theme::primary_tool)
                    .on_press(Message::LaunchRdp),
            ],
        ]
        .spacing(10),
    )
    .padding(18)
    .width(Length::Fixed(420.0))
    .style(theme::dialog)
    .into()
}
