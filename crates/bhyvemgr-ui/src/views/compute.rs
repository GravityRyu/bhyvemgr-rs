use crate::{theme, widgets::checkbox};
use bhyvemgr_core::model::vm::VmSession;
use iced::widget::{button, column, container, pick_list, row, scrollable, text, text_input};
use iced::{Alignment, Element, Length};

use crate::app::Message;

pub fn view_compute<'a>(
    vm: &'a VmSession,
    show_advanced: bool,
    supports_tpm: bool,
    has_swtpm: bool,
    legacy_firmware: bool,
) -> Element<'a, Message> {
    let g = |key: &str| match key {
        "bootrom" | "bootvars" => vm.bhyve.firmware(key, legacy_firmware),
        _ => vm.bhyve.get_global(key),
    };
    let b = |k: &str| vm.bhyve.get_global(k) == "true";

    let topology = match vm.bhyve.cpu_topology() {
        Some((cpus, product)) if u64::from(cpus) == product => format!("拓扑校验通过：{cpus} vCPU"),
        Some((cpus, product)) => format!("注意：拓扑乘积为 {product}，与 cpus ({cpus}) 不一致"),
        None => "请输入有效的正整数 CPU 拓扑".into(),
    };

    let field = |label: &'static str, key: &'static str, val: String| {
        column![
            text(label).size(12),
            text_input("", &val)
                .on_input(move |v| Message::GlobalChanged(key.to_string(), v))
                .padding(6)
                .size(13),
        ]
        .spacing(4)
        .width(Length::Fill)
    };

    let cpu_card = container(
        column![
            text("处理器拓扑 (Processor)").size(14),
            row![
                field("cpus (总核数)", "cpus", g("cpus")),
                field("sockets", "sockets", g("sockets")),
                field("cores", "cores", g("cores")),
                field("threads", "threads", g("threads")),
            ]
            .spacing(10),
            text(topology).size(12),
        ]
        .spacing(8),
    )
    .padding(14)
    .width(Length::Fill)
    .style(theme::card);

    let mem_presets = vec![
        "512M".to_string(),
        "1024M".to_string(),
        "2048M".to_string(),
        "4096M".to_string(),
        "8192M".to_string(),
        "16384M".to_string(),
        "32768M".to_string(),
    ];

    let mem_card = container(
        column![
            text("内存 (Memory)").size(14),
            row![
                field(
                    "memory.size (如 2048M / 4G)",
                    "memory.size",
                    g("memory.size")
                ),
                column![
                    text("常用预设").size(12),
                    pick_list(mem_presets, Some(g("memory.size")), |v| {
                        Message::GlobalChanged("memory.size".into(), v)
                    })
                    .text_size(13)
                    .padding(6)
                    .width(Length::Fill),
                ]
                .spacing(4)
                .width(Length::Fill),
            ]
            .spacing(10),
            row![
                checkbox("memory.wired (锁定物理内存)", b("memory.wired"))
                    .on_toggle(|v| Message::GlobalChanged("memory.wired".into(), v.to_string())),
                checkbox("memory.guest_in_core", b("memory.guest_in_core")).on_toggle(|v| {
                    Message::GlobalChanged("memory.guest_in_core".into(), v.to_string())
                }),
            ]
            .spacing(16)
            .wrap()
            .vertical_spacing(8),
        ]
        .spacing(8),
    )
    .padding(14)
    .width(Length::Fill)
    .style(theme::card);

    let sys_card = container(
        column![
            text("系统与固件 (System & Boot)").size(14),
            row![
                field("bootrom", "bootrom", g("bootrom")),
                field("bootvars", "bootvars", g("bootvars")),
            ]
            .spacing(10),
            row![
                field("uuid", "uuid", g("uuid")),
                field("keyboard.layout", "keyboard.layout", g("keyboard.layout")),
            ]
            .spacing(10),
            row![
                checkbox("rtc.use_localtime", b("rtc.use_localtime")).on_toggle(|v| {
                    Message::GlobalChanged("rtc.use_localtime".into(), v.to_string())
                }),
                checkbox("virtio_msix", b("virtio_msix"))
                    .on_toggle(|v| Message::GlobalChanged("virtio_msix".into(), v.to_string())),
                checkbox("destroy_on_poweroff", b("destroy_on_poweroff")).on_toggle(|v| {
                    Message::GlobalChanged("destroy_on_poweroff".into(), v.to_string())
                }),
            ]
            .spacing(16)
            .wrap()
            .vertical_spacing(8),
        ]
        .spacing(8),
    )
    .padding(14)
    .width(Length::Fill)
    .style(theme::card);

    let tpm_type = g("tpm.type");
    let mut tpm_types = vec!["关闭".to_string()];
    if supports_tpm && has_swtpm {
        tpm_types.push("swtpm".into());
    }
    if supports_tpm {
        tpm_types.push("passthru".into());
    }
    let selected = if tpm_type.is_empty() {
        "关闭".into()
    } else {
        tpm_type.clone()
    };
    let tpm_card = container(
        column![
            text("可信平台模块 (TPM)").size(14),
            row![
                column![
                    text("TPM 类型").size(12),
                    pick_list(tpm_types, Some(selected), |value| {
                        Message::GlobalChanged(
                            "tpm.type".into(),
                            if value == "关闭" {
                                String::new()
                            } else {
                                value
                            },
                        )
                    })
                    .text_size(13)
                    .padding(6)
                    .width(Length::Fill),
                ]
                .spacing(4)
                .width(Length::Fill),
                (!tpm_type.is_empty()).then(|| field(
                    "tpm.version",
                    "tpm.version",
                    g("tpm.version")
                )),
            ]
            .spacing(10),
            (!tpm_type.is_empty()).then(|| field("tpm.path", "tpm.path", g("tpm.path"))),
            (!supports_tpm)
                .then(|| text("此 FreeBSD 版本无法启用 TPM；仍可关闭已有配置。").size(12)),
            (supports_tpm && !has_swtpm)
                .then(|| text("未找到 swtpm 工具；仍可关闭已有配置或选择直通。").size(12)),
        ]
        .spacing(8),
    )
    .padding(14)
    .width(Length::Fill)
    .style(theme::card);

    let mut content = column![
        row![
            text("计算与固件").size(15).width(Length::Fill),
            button(
                text(if show_advanced {
                    "收起高级选项"
                } else {
                    "展开高级选项"
                })
                .size(12)
            )
            .padding([5, 10])
            .style(theme::tool)
            .on_press(Message::ToggleComputeAdvanced),
            button(text("保存配置").size(12))
                .padding([6, 14])
                .style(theme::primary_tool)
                .on_press_maybe((!vm.state.is_running()).then_some(Message::SaveBhyveConfig)),
        ]
        .spacing(8)
        .align_y(Alignment::Center),
        cpu_card,
        mem_card,
        sys_card,
        tpm_card,
    ]
    .spacing(12);

    if show_advanced {
        let adv_card = container(
            column![
                text("高级参数：ACPI / GDB 调试 / x86 / SMBIOS").size(14),
                row![
                    checkbox("acpi_tables", b("acpi_tables"))
                        .on_toggle(|v| Message::GlobalChanged("acpi_tables".into(), v.to_string())),
                    checkbox("acpi_tables_in_memory", b("acpi_tables_in_memory")).on_toggle(|v| {
                        Message::GlobalChanged("acpi_tables_in_memory".into(), v.to_string())
                    }),
                    checkbox("gdb.wait", b("gdb.wait"))
                        .on_toggle(|v| Message::GlobalChanged("gdb.wait".into(), v.to_string())),
                ]
                .spacing(16)
                .wrap()
                .vertical_spacing(8),
                row![
                    field("gdb.address", "gdb.address", g("gdb.address")),
                    field("gdb.port", "gdb.port", g("gdb.port")),
                ]
                .spacing(10),
                row![
                    checkbox("x86.mptable", b("x86.mptable"))
                        .on_toggle(|v| Message::GlobalChanged("x86.mptable".into(), v.to_string())),
                    checkbox("x86.x2apic", b("x86.x2apic"))
                        .on_toggle(|v| Message::GlobalChanged("x86.x2apic".into(), v.to_string())),
                    checkbox("x86.strictmsr", b("x86.strictmsr")).on_toggle(|v| {
                        Message::GlobalChanged("x86.strictmsr".into(), v.to_string())
                    }),
                    checkbox("x86.vmexit_on_hlt", b("x86.vmexit_on_hlt")).on_toggle(|v| {
                        Message::GlobalChanged("x86.vmexit_on_hlt".into(), v.to_string())
                    }),
                ]
                .spacing(12)
                .wrap()
                .vertical_spacing(8),
                row![
                    field("bios.vendor", "bios.vendor", g("bios.vendor")),
                    field(
                        "system.product_name",
                        "system.product_name",
                        g("system.product_name")
                    ),
                ]
                .spacing(10),
                field(
                    "board.manufacturer",
                    "board.manufacturer",
                    g("board.manufacturer")
                ),
            ]
            .spacing(10),
        )
        .padding(14)
        .width(Length::Fill)
        .style(theme::card);
        content = content.push(adv_card);
    }

    scrollable(content.padding(theme::PAGE_PADDING))
        .height(Length::Fill)
        .into()
}
