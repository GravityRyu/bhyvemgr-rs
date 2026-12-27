use iced::Alignment;
use iced::widget::{Button, Checkbox, Svg, button, container, row, svg, text};

use crate::app::Message;
use crate::theme;

pub fn checkbox<'a>(label: impl Into<String>, checked: bool) -> Checkbox<'a, Message> {
    iced::widget::checkbox(checked).label(label.into())
}

#[derive(Clone, Copy)]
pub enum Icon {
    Start,
    Stop,
    Force,
    Power,
    Computer,
    Copy,
    Add,
    Settings,
    Menu,
}

impl Icon {
    pub fn view(self, size: u32) -> Svg<'static> {
        self.with_state(size, true)
    }

    fn with_state(self, size: u32, enabled: bool) -> Svg<'static> {
        let lines = match self {
            Self::Start => r#"<path d="m7 4 13 8-13 8z"/>"#,
            Self::Stop => r#"<rect x="5" y="5" width="14" height="14" rx="1"/>"#,
            Self::Power => r#"<path d="M12 3v9M7 5a9 9 0 1 0 10 0"/>"#,
            Self::Force => r#"<path d="M4 7h16M9 7V4h6v3M6 7l1 13h10l1-13M10 10v7m4-7v7"/>"#,
            Self::Computer => {
                r#"<rect x="2" y="3" width="20" height="14" rx="2"/><path d="M12 17v4M7 21h10"/>"#
            }
            Self::Copy => {
                r#"<rect x="8" y="8" width="12" height="12" rx="2"/><path d="M16 8V6a2 2 0 0 0-2-2H6a2 2 0 0 0-2 2v8a2 2 0 0 0 2 2h2"/>"#
            }
            Self::Add => r#"<path d="M12 4v16M4 12h16"/>"#,
            Self::Settings => r#"<path d="M4 6h16M4 12h16M4 18h16M7 4v4m10 2v4m-7 2v4"/>"#,
            Self::Menu => r#"<path d="M4 6h16M4 12h16M4 18h16"/>"#,
        };
        let data = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" width="24" height="24" fill="none" stroke="black" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round">{lines}</svg>"#
        );
        svg(svg::Handle::from_memory(data.into_bytes()))
            .width(size)
            .height(size)
            .style(move |theme, _| svg::Style {
                color: Some(if !enabled {
                    iced::Color {
                        a: 0.45,
                        ..theme::tokens(theme).text2
                    }
                } else if matches!(self, Self::Force | Self::Power) {
                    theme::tokens(theme).danger
                } else {
                    theme::tokens(theme).text2
                }),
            })
    }
}

pub fn tool_button(
    icon: Icon,
    label: &'static str,
    enabled: bool,
    message: Message,
    primary: bool,
) -> Button<'static, Message> {
    button(
        container(
            row![icon.with_state(16, enabled), text(label).size(12)]
                .spacing(5)
                .align_y(Alignment::Center),
        )
        .center_y(24),
    )
    .height(32)
    .padding([4, 7])
    .style(if primary {
        theme::primary_tool
    } else {
        theme::tool
    })
    .on_press_maybe(enabled.then_some(message))
}
