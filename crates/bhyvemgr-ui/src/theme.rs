use futures::{SinkExt, StreamExt};
use iced::theme::Palette;
use iced::widget::{button, container};
use iced::{Border, Color, Shadow, Theme, Vector, color, stream};

pub const PAGE_PADDING: [u16; 2] = [14, 20];

#[derive(Clone, Copy)]
pub struct Tokens {
    pub view: Color,
    pub window: Color,
    pub header: Color,
    pub button: Color,
    pub sep: Color,
    pub line: Color,
    pub text: Color,
    pub text2: Color,
    pub accent: Color,
    pub selection: Color,
    pub ok: Color,
    pub warn: Color,
    pub danger: Color,
}

pub const LIGHT: Tokens = Tokens {
    view: color!(0xfcfcfc),
    window: color!(0xeff0f1),
    header: color!(0xdee0e2),
    button: color!(0xf7f7f8),
    sep: color!(0xd1d3d5),
    line: color!(0xb8babc),
    text: color!(0x232629),
    text2: color!(0x5b6670),
    accent: color!(0x3daee9),
    selection: color!(0xd2eafa),
    ok: color!(0x1f8a4c),
    warn: color!(0xf67400),
    danger: color!(0xb52c3c),
};
pub const DARK: Tokens = Tokens {
    view: color!(0x1d2023),
    window: color!(0x2a2e32),
    header: color!(0x31363b),
    button: color!(0x31363b),
    sep: color!(0x3e4247),
    line: color!(0x55595e),
    text: color!(0xfcfcfc),
    text2: color!(0xa7b0b8),
    accent: color!(0x3daee9),
    selection: color!(0x26485c),
    ok: color!(0x3ad07a),
    warn: color!(0xf67400),
    danger: color!(0xff838b),
};

impl Tokens {
    pub fn theme(self, dark: bool) -> Theme {
        Theme::custom(
            if dark {
                "BhyveMgr Breeze Dark"
            } else {
                "BhyveMgr Breeze Light"
            },
            Palette {
                background: self.view,
                text: self.text,
                primary: self.accent,
                success: self.ok,
                warning: self.warn,
                danger: self.danger,
            },
        )
    }
}

pub fn tokens(theme: &Theme) -> Tokens {
    if theme.palette().background.r < 0.5 {
        DARK
    } else {
        LIGHT
    }
}

pub fn watch() -> impl iced::futures::Stream<Item = crate::app::Message> {
    stream::channel(8, async |mut output| {
        // dark-light 3 creates the watcher through zbus's blocking API.
        let Ok((changes, initial)) = tokio::task::spawn_blocking(|| {
            let changes = dark_light::stream();
            let initial = dark_light::detect().unwrap_or(dark_light::Mode::Unspecified);
            (changes, initial)
        })
        .await
        else {
            return;
        };
        if output
            .send(crate::app::Message::SystemTheme(initial))
            .await
            .is_err()
        {
            return;
        }
        if let Ok(mut changes) = changes {
            while let Some(mode) = changes.next().await {
                if output
                    .send(crate::app::Message::SystemTheme(mode))
                    .await
                    .is_err()
                {
                    break;
                }
            }
        }
    })
}

pub fn chrome(theme: &Theme) -> container::Style {
    container::Style {
        background: Some(tokens(theme).window.into()),
        ..Default::default()
    }
}

pub fn titlebar(theme: &Theme) -> container::Style {
    container::Style {
        background: Some(tokens(theme).header.into()),
        ..Default::default()
    }
}

pub fn section(theme: &Theme) -> container::Style {
    container::Style {
        background: Some(tokens(theme).view.into()),
        ..Default::default()
    }
}

pub fn card(theme: &Theme) -> container::Style {
    let tok = tokens(theme);
    container::Style {
        background: Some(tok.view.into()),
        border: Border {
            width: 1.0,
            color: tok.sep,
            radius: 4.0.into(),
        },
        ..Default::default()
    }
}

pub fn current_step(theme: &Theme) -> container::Style {
    let mut style = card(theme);
    style.background = Some(tokens(theme).selection.into());
    style.border.color = tokens(theme).accent;
    style
}

pub fn tab(theme: &Theme, status: button::Status) -> button::Style {
    let tok = tokens(theme);
    button::Style {
        background: matches!(status, button::Status::Hovered | button::Status::Pressed)
            .then_some(tok.header.into()),
        text_color: tok.text,
        ..Default::default()
    }
}

pub fn danger(theme: &Theme, status: button::Status) -> button::Style {
    let tok = tokens(theme);
    let disabled = status == button::Status::Disabled;
    let tint = if disabled {
        Color {
            a: 0.45,
            ..tok.text2
        }
    } else {
        tok.danger
    };
    button::Style {
        background: Some(
            if matches!(status, button::Status::Hovered | button::Status::Pressed) {
                Color {
                    a: 0.12,
                    ..tok.danger
                }
                .into()
            } else {
                tok.button.into()
            },
        ),
        text_color: tint,
        border: Border {
            width: 1.0,
            color: tint,
            radius: 4.0.into(),
        },
        ..Default::default()
    }
}

pub fn dialog(theme: &Theme) -> container::Style {
    let tok = tokens(theme);
    container::Style {
        background: Some(tok.window.into()),
        border: Border {
            width: 1.0,
            color: tok.line,
            radius: 4.0.into(),
        },
        shadow: Shadow {
            color: Color::from_rgba(0.0, 0.0, 0.0, 0.40),
            offset: Vector::new(0.0, 8.0),
            blur_radius: 24.0,
        },
        ..Default::default()
    }
}

pub fn tool(theme: &Theme, status: button::Status) -> button::Style {
    control(theme, status, false, false)
}

pub fn primary_tool(theme: &Theme, status: button::Status) -> button::Style {
    control(theme, status, true, false)
}

pub fn selected(theme: &Theme, status: button::Status) -> button::Style {
    control(theme, status, true, true)
}

fn control(theme: &Theme, status: button::Status, outlined: bool, selected: bool) -> button::Style {
    let tok = tokens(theme);
    let interacting = matches!(status, button::Status::Hovered | button::Status::Pressed);
    let disabled = status == button::Status::Disabled;
    let color = if selected || interacting {
        tok.accent
    } else if outlined {
        tok.line
    } else {
        Color::TRANSPARENT
    };
    button::Style {
        background: if selected || interacting {
            Some(tok.selection.into())
        } else if outlined {
            Some(tok.button.into())
        } else {
            None
        },
        text_color: if disabled {
            Color {
                a: 0.45,
                ..tok.text
            }
        } else {
            tok.text
        },
        border: Border {
            width: 1.0,
            color,
            radius: 4.0.into(),
        },
        ..Default::default()
    }
}

pub fn tab_mark(theme: &Theme) -> container::Style {
    container::Style {
        background: Some(tokens(theme).accent.into()),
        ..Default::default()
    }
}

pub fn divider(theme: &Theme) -> container::Style {
    container::Style {
        background: Some(tokens(theme).sep.into()),
        ..Default::default()
    }
}

pub fn warning(theme: &Theme) -> container::Style {
    let tok = tokens(theme);
    container::Style {
        background: Some(tok.warn.into()),
        text_color: Some(LIGHT.text),
        border: Border {
            radius: 4.0.into(),
            ..Default::default()
        },
        ..Default::default()
    }
}
