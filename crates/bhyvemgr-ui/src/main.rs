mod app;
mod editor;
mod modals;
mod theme;
mod views;
mod widgets;

use std::fs::{File, OpenOptions};
use std::os::fd::AsRawFd;
use std::os::unix::fs::OpenOptionsExt;
use std::process::Command;

use bhyvemgr_core::config::app_conf::AppConfig;
use iced::{Font, Size, window};

fn find_freebsd_cjk_font() -> Option<(Vec<u8>, String)> {
    if let Ok(bytes) = std::fs::read("/usr/local/share/fonts/noto/NotoSansSC-Regular.otf") {
        return Some((bytes, "Noto Sans SC".into()));
    }
    if let Ok(output) = Command::new("fc-match")
        .args([
            "-f",
            "%{file}\t%{family[0]}\t%{lang}",
            "sans-serif:lang=zh-cn",
        ])
        .output()
    {
        if let Ok(result) = String::from_utf8(output.stdout) {
            let mut fields = result.split('\t');
            if let (Some(path), Some(family), Some(languages)) =
                (fields.next(), fields.next(), fields.next())
            {
                if languages.split('|').any(|lang| lang.starts_with("zh")) {
                    if let Ok(bytes) = std::fs::read(path) {
                        return Some((bytes, family.to_owned()));
                    }
                }
            }
        }
    }
    let candidates = [
        (
            "/usr/local/share/fonts/noto/NotoSansCJKsc-Regular.otf",
            "Noto Sans CJK SC",
        ),
        (
            "/usr/local/share/fonts/noto/NotoSansCJK-Regular.ttc",
            "Noto Sans CJK SC",
        ),
        (
            "/usr/local/share/fonts/noto-sc/NotoSansSC-Regular.otf",
            "Noto Sans SC",
        ),
        (
            "/usr/local/share/fonts/wqy/wqy-microhei.ttc",
            "WenQuanYi Micro Hei",
        ),
        (
            "/usr/local/share/fonts/SourceHanSansCN/SourceHanSansCN-Regular.otf",
            "Source Han Sans CN",
        ),
    ];
    candidates.into_iter().find_map(|(path, family)| {
        std::fs::read(path)
            .ok()
            .map(|bytes| (bytes, family.to_owned()))
    })
}

fn single_instance() -> std::io::Result<File> {
    let path = AppConfig::gui_conf_path().with_file_name("bhyvemgr-rs.lock");
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let lock = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path)?;
    if unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(lock)
}

fn main() -> std::process::ExitCode {
    if std::env::var_os("WAYLAND_DISPLAY").is_none_or(|display| display.is_empty()) {
        eprintln!("BhyveMgr-RS requires a Wayland session (WAYLAND_DISPLAY is unset).");
        return std::process::ExitCode::FAILURE;
    }
    let _lock = match single_instance() {
        Ok(lock) => lock,
        Err(error) => {
            eprintln!("无法启动 BhyveMgr-RS：已有实例或无法打开实例锁（{error}）");
            return std::process::ExitCode::FAILURE;
        }
    };
    if let Err(error) = run() {
        eprintln!("BhyveMgr-RS: {error}");
        return std::process::ExitCode::FAILURE;
    }
    std::process::ExitCode::SUCCESS
}

fn run() -> iced::Result {
    let cfg = AppConfig::load_or_default();
    let cjk = find_freebsd_cjk_font();
    let window_size = Size::new(cfg.window_width, cfg.window_height);
    let decorations = !cfg.breeze_csd;
    let has_cjk = cjk.is_some();
    let mut builder = iced::application(
        move || app::App::new(cfg.clone(), has_cjk),
        app::App::update,
        app::App::view,
    )
    .title(app::App::title)
    .subscription(app::App::subscription)
    .theme(app::App::theme)
    .window(window::Settings {
        size: window_size,
        min_size: Some(Size::new(920.0, 620.0)),
        decorations,
        #[cfg(any(
            target_os = "linux",
            target_os = "freebsd",
            target_os = "dragonfly",
            target_os = "openbsd",
            target_os = "netbsd"
        ))]
        platform_specific: window::settings::PlatformSpecific {
            application_id: "bhyvemgr-rs".into(),
            ..Default::default()
        },
        ..Default::default()
    });

    if let Some((font_bytes, family)) = cjk {
        builder = builder
            .font(font_bytes)
            .default_font(Font::with_name(Box::leak(family.into_boxed_str())));
    }

    builder.run()
}
