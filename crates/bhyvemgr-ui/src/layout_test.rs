use super::*;
use iced::advanced::{
    Shell, clipboard,
    layout::{Layout, Limits},
    renderer::{Renderer as _, Style},
    widget::Tree,
};
use iced::{Pixels, Rectangle};
use iced_tiny_skia::graphics::{Viewport, text::font_system};
use tiny_skia::{Mask, Pixmap};

fn render_layout(app: &App, font: Font, width: u32, height: u32, path: &Path) {
    let mut renderer = iced_tiny_skia::Renderer::new(font, Pixels(16.0));
    let theme = app.theme().unwrap();
    let palette = theme.palette();
    let view_size = Size::new(width as f32, height as f32);
    let viewport = Rectangle::with_size(view_size);
    let mut root = app.view();
    let mut tree = Tree::new(root.as_widget());
    let node = root.as_widget_mut().layout(
        &mut tree,
        &mut renderer,
        &Limits::new(Size::ZERO, view_size),
    );
    assert!(node.size().width <= view_size.width + 1.0);
    assert!(node.size().height <= view_size.height + 1.0);
    let mut messages = Vec::new();
    root.as_widget_mut().update(
        &mut tree,
        &iced::Event::Window(window::Event::RedrawRequested(iced::time::Instant::now())),
        Layout::new(&node),
        iced::mouse::Cursor::Unavailable,
        &renderer,
        &mut clipboard::Null,
        &mut Shell::new(&mut messages),
        &viewport,
    );
    renderer.reset(viewport);
    root.as_widget().draw(
        &tree,
        &mut renderer,
        &theme,
        &Style {
            text_color: palette.text,
        },
        Layout::new(&node),
        iced::mouse::Cursor::Unavailable,
        &viewport,
    );
    let mut pixels = Pixmap::new(width, height).unwrap();
    let mut mask = Mask::new(width, height).unwrap();
    renderer.draw(
        &mut pixels.as_mut(),
        &mut mask,
        &Viewport::with_physical_size(Size::new(width, height), 1.0),
        &[viewport],
        palette.background,
    );
    // The Wayland presentation buffer is BGRA, while PNG expects RGBA.
    for pixel in pixels.data_mut().chunks_exact_mut(4) {
        pixel.swap(0, 2);
    }
    pixels.save_png(path).unwrap();
}

#[test]
#[ignore = "explicit headless visual review; writes PNGs to BHYVEMGR_LAYOUT_REPORTS"]
fn headless_layout_screenshots() {
    let reports = std::env::var_os("BHYVEMGR_LAYOUT_REPORTS")
        .map(std::path::PathBuf::from)
        .expect("set BHYVEMGR_LAYOUT_REPORTS to the output directory");
    std::fs::create_dir_all(&reports).unwrap();
    let font = crate::find_freebsd_cjk_font()
        .map(|(bytes, family)| {
            font_system().write().unwrap().load_font(bytes.into());
            Font::with_name(Box::leak(family.into_boxed_str()))
        })
        .unwrap_or(Font::DEFAULT);
    let (mut app, startup) = App::new(AppConfig::default(), true);
    drop(startup);
    app.config.use_zfs = true;
    app.config.use_pf = true;
    app.daemon_connected = true;
    app.connecting = false;
    app.draw_csd = true;
    app.tools.firmware = true;
    app.tools.vnc = true;
    app.tools.rdp = true;
    app.status_banner =
        "这是一条较长的状态通知，用来确认文字在窗口变窄后可以换行，并且不会覆盖关机控件。"
            .repeat(3);
    let conf = r#"cpus=4
sockets=1
cores=4
threads=1
memory.size=8G
bootrom=/usr/local/share/uefi-firmware/BHYVE_UEFI.fd
bootvars=/DATA/virtual-machine-example/firmware/guest-bootvars.fd
pci.0.0.0.device=hostbridge
pci.0.3.0.device=nvme
pci.0.3.0.path=/DATA/virtual-machine-example/long-directory-name-for-layout-review/virtual-disk-image.raw
pci.0.10.0.device=virtio-net
pci.0.10.0.backend=tap10
pci.0.10.0.mac=58:9c:fc:00:00:10
pci.0.29.0.device=fbuf
pci.0.29.0.tcp=127.0.0.1:5900
pci.0.29.0.w=1280
pci.0.29.0.h=800
pci.0.31.0.device=lpc
lpc.com1.path=/dev/nmdm-mock.1A
"#;
    let mut running = VmSession::orphan("mockrunning".into());
    running.load_error = None;
    running.bhyve = BhyveConfig::parse(conf, &running.vm_id);
    running.state = VmState::Running;
    running.meta.display_name = "Mock running virtual machine with a very long example name".into();
    running.meta.system_version = "FreeBSD 15.0 · example guest with a long system label".into();
    running.meta.rdp = true;
    running.pid = Some(1234);
    let mut stopped = VmSession::orphan("mockstopped".into());
    stopped.load_error = None;
    stopped.bhyve = BhyveConfig::parse(conf, &stopped.vm_id);
    stopped.dataset = Some("DATA/bhyvemgr/a-long-dataset-name-that-must-wrap-without-hiding-snapshot-actions/mockstopped".into());
    stopped
        .snapshots
        .push(bhyvemgr_core::model::vm::ZfsSnapshotItem {
            full_name: format!(
                "{}@before-upgrade-with-a-long-description-for-layout-review",
                stopped.dataset.as_deref().unwrap()
            ),
            used: "1.2G".into(),
            creation: "2026-12-20 14:50".into(),
            referenced: "12.5G".into(),
        });
    stopped.meta.nat = true;
    stopped.meta.pf = true;
    stopped.meta.ipaddress = "192.0.2.35".into();
    stopped.pf_rules.redirect.push(PfRedirectRule {
        af: "inet".into(),
        proto: "tcp".into(),
        src: "192.0.2.0/24".into(),
        host_port: "8443".into(),
        vm_port: "443".into(),
    });
    stopped.state = VmState::Stopped;
    stopped.meta.system_version = "FreeBSD 15.0".into();
    app.bridges = vec!["bhyve0".into(), "bridge1".into()];
    app.config.bridge_interface = "bhyve0".into();
    if let Some(BhyveDevice::Network(nic)) = stopped
        .bhyve
        .devices
        .iter_mut()
        .find(|device| matches!(device, BhyveDevice::Network(_)))
    {
        nic.attachment = NetworkAttachment::Bridged("bridge1".into());
    }
    app.vms = vec![running, stopped];
    for (width, height) in [(920, 620), (1280, 800), (1293, 716)] {
        app.config.theme_mode = if width == 1293 {
            ThemePreference::Dark
        } else {
            ThemePreference::Light
        };
        app.active_tab = DetailTab::Overview;
        app.selected_vm_id = Some(app.vms[0].vm_id.clone());
        app.active_modal = ActiveModal::None;
        render_layout(
            &app,
            font,
            width,
            height,
            &reports.join(format!("running-{width}.png")),
        );
        app.active_modal = ActiveModal::ForceConfirm(app.vms[0].vm_id.clone());
        render_layout(
            &app,
            font,
            width,
            height,
            &reports.join(format!("force-{width}.png")),
        );
        app.active_modal = ActiveModal::None;
        app.selected_vm_id = Some(app.vms[1].vm_id.clone());
        app.selected_device_idx = app.vms[1]
            .bhyve
            .devices
            .iter()
            .position(|device| matches!(device, BhyveDevice::Storage(_)));
        for (tab, name) in [
            (DetailTab::Compute, "compute"),
            (DetailTab::Devices, "devices"),
            (DetailTab::Snapshots, "snapshots"),
            (DetailTab::Firewall, "firewall"),
        ] {
            app.active_tab = tab;
            render_layout(
                &app,
                font,
                width,
                height,
                &reports.join(format!("{name}-{width}.png")),
            );
        }
        app.active_tab = DetailTab::Devices;
        app.selected_device_idx = app.vms[1]
            .bhyve
            .devices
            .iter()
            .position(|device| matches!(device, BhyveDevice::Network(_)));
        render_layout(
            &app,
            font,
            width,
            height,
            &reports.join(format!("network-{width}.png")),
        );
        app.active_tab = DetailTab::Overview;
        app.active_modal = ActiveModal::CreateWizard;
        app.wizard = CreateWizardState::default();
        app.wizard.network_attachment = NetworkAttachment::Bridged("bridge1".into());
        app.wizard.iso_path = "/DATA/images/freebsd/test-images/very-long-directory-name/FreeBSD-15.0-RELEASE-amd64-disc1.iso".into();
        for step in 1..=3 {
            app.wizard.step = step;
            render_layout(
                &app,
                font,
                width,
                height,
                &reports.join(format!("wizard-{step}-{width}.png")),
            );
        }
        app.active_modal = ActiveModal::Settings;
        app.settings_draft = Some(app.config.clone());
        for (section, name) in [
            (SettingsSection::GeneralZfs, "general"),
            (SettingsSection::NetworkPf, "network"),
            (SettingsSection::ToolPaths, "tools"),
            (SettingsSection::Diagnostics, "diagnostics"),
        ] {
            app.settings_section = section;
            render_layout(
                &app,
                font,
                width,
                height,
                &reports.join(format!("settings-{name}-{width}.png")),
            );
        }
        app.active_modal = ActiveModal::None;
    }
}
