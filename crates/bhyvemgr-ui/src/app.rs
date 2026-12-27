use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::OnceLock;
use std::time::Duration;

use bhyvemgr_core::config::app_conf::{AppConfig, ThemePreference};
use bhyvemgr_core::config::bhyve_conf::BhyveConfig;
use bhyvemgr_core::config::pf_rules::PfRedirectRule;
use bhyvemgr_core::config::vm_meta::VmMeta;
use bhyvemgr_core::ipc::client::{BhyvemgrdClient, DaemonEvent};
use bhyvemgr_core::model::device::*;
use bhyvemgr_core::model::os_catalog::SystemType;
use bhyvemgr_core::model::vm::{VmSession, VmState, normalize_vm_names, suggest_id};
use bhyvemgr_core::sys::freebsd::{
    check_kernel_modules, check_osreldate, check_vm_pid, executable, firmware_path,
    generate_bhyve_mac, host_limits, interfaces, load_all_vms,
};
use bhyvemgr_core::sys::lifecycle::{
    cleanup_vm_runtime, create_vm, delete_vm_with_force, rename_vm, save_hardware, start_vm,
    stop_vm_with_escalation,
};
use bhyvemgr_core::sys::provision::{CloudInitParams, CloudInitSource, download_and_convert_image};
use bhyvemgr_core::sys::reconcile::{reconcile, remove_missing};
use bhyvemgr_core::sys::viewers::{launch_rdp, launch_vnc};
use bhyvemgr_core::sys::zfs::{list_vm_snapshots, vm_dataset};
use futures::SinkExt;
use iced::widget::{
    Space, button, column, container, row, rule::horizontal as horizontal_rule, scrollable, stack,
    text, text_input,
};
use iced::{
    Alignment, Color, Element, Font, Length, Size, Subscription, Task, Theme, clipboard, keyboard,
    mouse, stream, window,
};
use tokio::sync::oneshot;
use uuid::Uuid;

use crate::editor::{EditSection, VmDraft};
use crate::modals::create_wizard::{
    CloudInitMode, CreateWizardState, WizardDiskMode, WizardMsg, view_create_wizard,
};
use crate::modals::rdp::{RdpModalState, view_rdp_modal};
use crate::modals::settings::{
    SettingsChecks, SettingsMsg, SettingsSection, Tool, view_settings_modal,
};
use crate::theme::{self, DARK, LIGHT};
use crate::views::compute::view_compute;
use crate::views::devices::{view_add_device_modal, view_devices};
use crate::views::firewall::{Field as PfField, RuleEditor, RuleList, view_firewall};
use crate::views::header::{view_header, vm_actions};
use crate::views::overview::view_overview;
use crate::views::sidebar::view_sidebar;
use crate::views::snapshots::view_snapshots;
use crate::widgets::{Icon, tool_button};

static SHARED_CLIENT: OnceLock<BhyvemgrdClient> = OnceLock::new();

fn daemon_client() -> &'static BhyvemgrdClient {
    SHARED_CLIENT.get_or_init(BhyvemgrdClient::new)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FilterMode {
    All,
    Running,
    Stopped,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DetailTab {
    Overview,
    Compute,
    Devices,
    Snapshots,
    Firewall,
}

#[derive(Debug, Clone)]
pub enum ActiveModal {
    None,
    AddDevice,
    CreateWizard,
    Settings,
    Rdp,
    Rename(String),
    DeleteConfirm(bool),
    ForceConfirm(String),
    DiscardChanges(String, Box<Message>),
    SnapshotConfirm(String, bool),
    ConfigPreview,
}

#[derive(Debug, Clone)]
pub enum DeviceFieldMsg {
    PciSlot(String),
    StorageController(StorageController),
    StorageSize(String),
    NetworkModel(NetworkModel),
    NetworkAttachment(NetworkAttachment),
    Path(String),
    Text(&'static str, String),
    Flag(&'static str, bool),
}

#[derive(Debug, Clone)]
pub enum Message {
    RuntimeCleaned(String),
    Daemon(DaemonEvent),
    ConnectResult(Result<(), String>),
    Connecting,
    Reconciled(u64, u64, Result<Vec<VmSession>, String>),
    SystemTheme(dark_light::Mode),
    Shortcut(keyboard::Event),
    Resize(window::Id, Size),
    ResizeChecked(u64, Size, bool),
    SaveDimensions(u64),
    WindowAction(WindowAction),
    CloseWindow(window::Id),
    CycleTheme,
    SearchChanged(String),
    SetFilter(FilterMode),
    SelectVm(String),
    SwitchTab(DetailTab),
    ReloadVms,
    RefreshBridges,
    LoadedVms(u64, Vec<VmSession>, Vec<&'static str>),

    // VM actions
    StartVm,
    StartVmDone(String, Result<u32, String>),
    StopVm(bool),
    OpenForceConfirm,
    StopVmDone(String, Result<(), String>),
    LaunchVnc,
    OpenRdpModal,
    RdpUserChanged(String),
    RdpPassChanged(String),
    RdpResChanged(String),
    LaunchRdp,
    CopyText(String, String),

    // Metadata & Bhyve config
    MetaTypeChanged(SystemType),
    MetaVersionChanged(String),
    MetaDescriptionChanged(String),
    MetaIp4Changed(String),
    MetaIp6Changed(String),
    MetaRdpToggled(bool),
    MetaIpv6Toggled(bool),
    MetaNatToggled(bool),
    MetaPfToggled(bool),
    SaveVmMeta,
    GlobalChanged(String, String),
    ToggleComputeAdvanced,
    SaveBhyveConfig,
    HardwareSaved(String, Result<BhyveConfig, String>),

    // Devices
    SelectDevice(usize),
    EditDevice(usize, DeviceFieldMsg),
    RemoveDevice(usize),
    OpenAddDeviceModal,
    ConfirmAddDevice(DeviceKind),

    // Snapshots
    SnapshotSuffixChanged(String),
    CreateSnapshot,
    RollbackSnapshot(String),
    DeleteSnapshot(String),
    ConfirmSnapshot,
    SnapshotOpDone(
        String,
        Result<(String, Vec<bhyvemgr_core::model::vm::ZfsSnapshotItem>), String>,
    ),

    // Firewall
    EditPfField(PfField, String),
    AddPfRule(RuleList),
    AddPfRedirect(String, String),
    RemovePfRule(RuleList, usize),
    SavePf(bool),
    PfOpDone(String, Result<(), String>),

    // Rename & Delete
    OpenRenameModal,
    RenameInputChanged(String),
    ConfirmRename,
    RenameDone(String, Result<(String, String), String>),
    OpenDeleteConfirm,
    ConfirmDelete,
    ConfirmText(String),
    DiscardEdits,
    RemoveMissing,
    DeleteDone(String, bool, Result<(), String>),

    // Other modals
    OpenCreateWizard,
    Wizard(WizardMsg),
    WizardDownloadDone(Uuid, Result<String, String>),
    WizardDownloadProgress(Uuid, u64, Option<u64>),
    WizardCreateDone(Result<VmSession, String>),
    OpenSettingsModal,
    Settings(SettingsMsg),
    SettingsSaved(bool, Result<AppConfig, String>),
    OpenConfigPreview,
    ConfigPreviewLoaded(Result<String, String>),
    CloseModal,
}

#[derive(Debug, Clone, Copy)]
pub enum WindowAction {
    Drag,
    Minimize,
    Maximize,
    Close,
    Resize(window::Direction),
}

impl Message {
    fn restrict_text_input(&mut self) -> bool {
        if let Self::MetaDescriptionChanged(input) | Self::Wizard(WizardMsg::Description(input)) =
            self
        {
            input.retain(|ch| !matches!(ch, '\r' | '\n'));
            return true;
        }
        let input = match self {
            Self::SearchChanged(input)
            | Self::RdpUserChanged(input)
            | Self::RdpResChanged(input)
            | Self::MetaIp4Changed(input)
            | Self::MetaIp6Changed(input)
            | Self::GlobalChanged(_, input)
            | Self::SnapshotSuffixChanged(input)
            | Self::EditPfField(_, input)
            | Self::RenameInputChanged(input)
            | Self::ConfirmText(input) => input,
            Self::EditDevice(
                _,
                DeviceFieldMsg::Text(_, input)
                | DeviceFieldMsg::PciSlot(input)
                | DeviceFieldMsg::StorageSize(input)
                | DeviceFieldMsg::Path(input),
            ) => input,
            Self::Wizard(
                WizardMsg::RawName(input)
                | WizardMsg::Cpus(input)
                | WizardMsg::MemoryMb(input)
                | WizardMsg::DiskSizeGb(input)
                | WizardMsg::IsoPath(input)
                | WizardMsg::ImageUrl(input)
                | WizardMsg::ImageFile(input)
                | WizardMsg::Checksum(input)
                | WizardMsg::CiDirectory(input)
                | WizardMsg::CiUsername(input)
                | WizardMsg::CiSshKey(input)
                | WizardMsg::CiIpv4Cidr(input)
                | WizardMsg::CiGw4(input)
                | WizardMsg::CiDns4(input),
            ) => input,
            Self::Settings(
                SettingsMsg::ImagesPath(input)
                | SettingsMsg::VmPath(input)
                | SettingsMsg::ZfsPool(input)
                | SettingsMsg::ZfsOpts(input)
                | SettingsMsg::BridgeIf(input)
                | SettingsMsg::Subnet(input)
                | SettingsMsg::Ipv6Prefix(input)
                | SettingsMsg::ExtIf(input)
                | SettingsMsg::ExtIp4(input)
                | SettingsMsg::RdpArgs(input)
                | SettingsMsg::Tool(_, input),
            ) => input,
            _ => return true,
        };
        let len = input.len();
        input.retain(|ch| ch.is_ascii() && !ch.is_ascii_control());
        len == input.len()
    }
}

enum VmJob {
    Runtime,
    Stop(Option<oneshot::Sender<()>>),
    Write(Option<String>),
}

pub struct App {
    pub config: AppConfig,
    pub bridges: Vec<String>,
    pub vms: Vec<VmSession>,
    pub selected_vm_id: Option<String>,
    pub filter: FilterMode,
    pub search_query: String,
    pub active_tab: DetailTab,
    pub selected_device_idx: Option<usize>,
    pub show_compute_advanced: bool,
    pub snapshot_suffix: String,
    pub pf_editor: RuleEditor,
    pub active_modal: ActiveModal,
    pub wizard: CreateWizardState,
    pub settings_section: SettingsSection,
    settings_draft: Option<AppConfig>,
    settings_checks: SettingsChecks,
    pub rdp_state: RdpModalState,
    pub daemon_connected: bool,
    pub connecting: bool,
    reconnect_epoch: u64,
    buffered_events: Vec<DaemonEvent>,
    pub busy: bool,
    vm_jobs: HashMap<String, VmJob>,
    load_epoch: u64,
    pub status_banner: String,
    modal_notice: Option<String>,
    pub system_theme: dark_light::Mode,
    pub osrel: u64,
    pub max_cpus: u32,
    pub max_memory: u64,
    pub host_label: String,
    cjk_available: bool,
    pub confirmed_name: String,
    drafts: HashMap<String, VmDraft>,
    can_create_disk: bool,
    pending_size: bool,
    resize_epoch: u64,
    geometry_epoch: u64,
    geometry_timer: Option<iced::task::Handle>,
    maximized: bool,
    pub restart_required: bool,
    pub tools: ToolStatus,
    preview: String,
    draw_csd: bool,
    download: Option<(Uuid, iced::task::Handle)>,
}

pub struct ToolStatus {
    pub vnc: bool,
    pub rdp: bool,
    firmware: bool,
    qemu: bool,
    tpm: bool,
}

impl ToolStatus {
    fn scan(cfg: &AppConfig) -> Self {
        Self {
            vnc: executable(&cfg.vncviewer_cmd),
            rdp: executable(&cfg.xfreerdp_cmd),
            firmware: Path::new(firmware_path()).is_file(),
            qemu: executable(&cfg.qemu_img_cmd),
            tpm: executable(&cfg.swtpm_cmd) && executable(&cfg.swtpm_ioctl_cmd),
        }
    }
}

impl App {
    pub fn new(config: AppConfig, cjk_available: bool) -> (Self, Task<Message>) {
        let osrel = check_osreldate();
        let (max_cpus, max_memory) = host_limits();
        let tools = ToolStatus::scan(&config);
        let draw_csd = config.breeze_csd;
        let pf_editor = RuleEditor {
            interface: config.bridge_interface.clone(),
            ..Default::default()
        };
        let mut app = Self {
            config,
            bridges: bhyvemgr_core::sys::freebsd::bridge_interfaces(),
            vms: Vec::new(),
            selected_vm_id: None,
            filter: FilterMode::All,
            search_query: String::new(),
            active_tab: DetailTab::Overview,
            selected_device_idx: Some(0),
            show_compute_advanced: false,
            snapshot_suffix: String::new(),
            pf_editor,
            active_modal: ActiveModal::None,
            wizard: CreateWizardState::default(),
            settings_section: SettingsSection::GeneralZfs,
            settings_draft: None,
            settings_checks: SettingsChecks::default(),
            rdp_state: RdpModalState::default(),
            daemon_connected: false,
            connecting: true,
            reconnect_epoch: 0,
            buffered_events: Vec::new(),
            busy: false,
            vm_jobs: HashMap::new(),
            load_epoch: 0,
            status_banner: "正在加载本地虚拟机配置…".into(),
            modal_notice: None,
            system_theme: dark_light::Mode::Unspecified,
            osrel,
            max_cpus,
            max_memory,
            cjk_available,
            host_label: format!(
                "FreeBSD {}.{} · {}",
                osrel / 100000,
                osrel / 1000 % 100,
                if cfg!(target_arch = "x86_64") {
                    "amd64"
                } else {
                    std::env::consts::ARCH
                }
            ),
            confirmed_name: String::new(),
            drafts: HashMap::new(),
            can_create_disk: false,
            pending_size: false,
            resize_epoch: 0,
            geometry_epoch: 0,
            geometry_timer: None,
            maximized: false,
            restart_required: false,
            tools,
            preview: String::new(),
            draw_csd,
            download: None,
        };

        let load = app.load_vms();
        (app, load)
    }

    fn load_vms(&mut self) -> Task<Message> {
        self.load_epoch += 1;
        let epoch = self.load_epoch;
        let cfg = self.config.clone();
        Task::perform(
            async move {
                tokio::task::spawn_blocking(move || {
                    if let Err(error) = cfg.initialize_files() {
                        tracing::warn!(%error, "initialize configuration");
                    }
                    (load_all_vms(&cfg), check_kernel_modules())
                })
                .await
                .unwrap_or_default()
            },
            move |(vms, modules)| Message::LoadedVms(epoch, vms, modules),
        )
    }

    pub fn title(&self) -> String {
        if let Some(vm) = self.current_vm() {
            format!("BhyveMgr — {} (Wayland)", vm.display_name())
        } else {
            "BhyveMgr — FreeBSD bhyve 管理器 (Wayland)".to_string()
        }
    }

    pub fn theme(&self) -> Option<Theme> {
        let dark = match self.config.theme_mode {
            ThemePreference::System => self.system_theme == dark_light::Mode::Dark,
            ThemePreference::Dark => true,
            ThemePreference::Light => false,
        };
        Some(if dark {
            DARK.theme(true)
        } else {
            LIGHT.theme(false)
        })
    }

    pub fn subscription(&self) -> Subscription<Message> {
        let daemon_sub = Subscription::run(|| {
            stream::channel(64, async |mut sender| {
                let mut rx = daemon_client().subscribe();
                let socket = std::env::var("BHYVEMGRD_SOCKET").ok();
                let mut backoff = 1;
                loop {
                    if !daemon_client().is_connected().await {
                        if sender.send(Message::Connecting).await.is_err() {
                            break;
                        }
                        let result = daemon_client()
                            .connect(socket.as_deref())
                            .await
                            .map_err(|e| e.to_string());
                        let failed = result.is_err();
                        if sender.send(Message::ConnectResult(result)).await.is_err() {
                            break;
                        }
                        if failed {
                            tokio::time::sleep(Duration::from_secs(backoff)).await;
                            backoff = (backoff * 2).min(30);
                            continue;
                        }
                        backoff = 1;
                    }
                    match rx.recv().await {
                        Ok(event) => {
                            let disconnected = matches!(event, DaemonEvent::Disconnected(_));
                            if sender.send(Message::Daemon(event)).await.is_err() {
                                break;
                            }
                            if disconnected {
                                tokio::time::sleep(Duration::from_secs(1)).await;
                            }
                        }
                        Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                        Err(_) => break,
                    }
                }
            })
        });

        let theme_sub = if self.config.theme_mode == ThemePreference::System {
            Subscription::run(theme::watch)
        } else {
            Subscription::none()
        };

        Subscription::batch([
            daemon_sub,
            theme_sub,
            keyboard::listen().map(Message::Shortcut),
            window::resize_events().map(|(id, size)| Message::Resize(id, size)),
            window::close_requests().map(Message::CloseWindow),
        ])
    }

    pub fn current_vm(&self) -> Option<&VmSession> {
        let id = self.selected_vm_id.as_deref()?;
        self.vms.iter().find(|v| v.vm_id == id)
    }

    pub fn current_vm_mut(&mut self) -> Option<&mut VmSession> {
        let id = self.selected_vm_id.as_deref()?.to_string();
        self.vms.iter_mut().find(|v| v.vm_id == id)
    }

    pub fn can_command(&self, vm: &VmSession) -> bool {
        self.daemon_connected
            && !self.restart_required
            && !self.busy
            && !self.vm_jobs.contains_key(&vm.vm_id)
    }

    pub fn can_force(&self, vm: &VmSession) -> bool {
        self.daemon_connected
            && !self.restart_required
            && !vm.legacy_id()
            && vm.load_error.is_none()
            && (match self.vm_jobs.get(&vm.vm_id) {
                Some(VmJob::Stop(Some(_))) => vm.state == VmState::Stopping,
                None => matches!(vm.state, VmState::Running | VmState::Stopping),
                _ => false,
            })
    }

    fn can_edit(&self, vm: &VmSession) -> bool {
        self.can_command(vm) && !vm.state.is_running() && vm.load_error.is_none()
    }

    fn can_edit_pf(&self, vm: &VmSession) -> bool {
        self.can_command(vm)
            && !vm.state.is_transition()
            && !vm.legacy_id()
            && vm.load_error.is_none()
            && self.config.use_pf
    }

    fn remember_draft(&mut self, section: EditSection) {
        if let Some(vm) = self
            .vms
            .iter()
            .find(|vm| Some(&vm.vm_id) == self.selected_vm_id.as_ref())
        {
            self.drafts
                .entry(vm.vm_id.clone())
                .or_default()
                .remember(section, vm);
        }
    }

    fn clear_draft(&mut self, id: &str, section: EditSection) {
        if let Some(draft) = self.drafts.get_mut(id) {
            draft.clear(section);
            if draft.is_empty() {
                self.drafts.remove(id);
            }
        }
    }

    fn refresh_storage_input(&mut self) {
        self.can_create_disk = self
            .current_vm()
            .and_then(|vm| vm.bhyve.devices.get(self.selected_device_idx?))
            .is_some_and(|device| {
                matches!(device, BhyveDevice::Storage(disk)
                if disk.controller != StorageController::AhciCd && !Path::new(&disk.path).exists())
            });
    }

    fn refresh_vms(&mut self, mut fresh: Vec<VmSession>) {
        for current in &self.vms {
            let draft = self.drafts.get_mut(&current.vm_id);
            let job = self.vm_jobs.get(&current.vm_id);
            if let Some(vm) = fresh.iter_mut().find(|vm| vm.vm_id == current.vm_id) {
                if matches!(job, Some(VmJob::Write(_))) {
                    *vm = current.clone();
                } else {
                    if let Some(draft) = draft {
                        draft.overlay(current, vm);
                    }
                    if job.is_some() {
                        (vm.state, vm.pid) = (current.state, current.pid);
                    }
                }
            } else if self.daemon_connected && current.load_error.is_some()
                || job.is_some()
                || draft.is_some()
            {
                let mut vm = current.clone();
                if job.is_none() && vm.load_error.is_none() {
                    vm.load_error = Some("磁盘上找不到配置；未保存的草稿仍保留".into());
                }
                fresh.push(vm);
            }
        }
        self.vms = fresh;
        if self.current_vm().is_none() {
            if matches!(
                self.active_modal,
                ActiveModal::Rename(_)
                    | ActiveModal::DeleteConfirm(_)
                    | ActiveModal::ForceConfirm(_)
                    | ActiveModal::DiscardChanges(..)
                    | ActiveModal::SnapshotConfirm(..)
            ) {
                self.active_modal = ActiveModal::None;
            }
            self.selected_vm_id = self.vms.first().map(|vm| vm.vm_id.clone());
            self.selected_device_idx = Some(0);
        }
        self.refresh_storage_input();
    }

    fn begin_vm_write(&mut self, id: &str) {
        self.vm_jobs.insert(id.to_owned(), VmJob::Write(None));
    }

    fn finish_vm_write(&mut self, id: &str) -> Task<Message> {
        // A disk scan started before the write may contain the old settings.
        self.load_epoch += 1;
        if let Some(VmJob::Write(Some(state))) = self.vm_jobs.remove(id) {
            return self.update(Message::Daemon(DaemonEvent::VmStateChanged {
                vmname: id.into(),
                state,
            }));
        }
        Task::none()
    }

    fn save_geometry_later(&mut self) -> Task<Message> {
        if !self.pending_size || self.busy {
            return Task::none();
        }
        self.geometry_epoch += 1;
        let epoch = self.geometry_epoch;
        let (task, timer) = Task::perform(
            async { tokio::time::sleep(Duration::from_millis(500)).await },
            move |()| Message::SaveDimensions(epoch),
        )
        .abortable();
        self.geometry_timer = Some(timer.abort_on_drop());
        task
    }

    fn next_tap(&self) -> String {
        let used: std::collections::BTreeSet<_> = self
            .vms
            .iter()
            .flat_map(VmSession::network_backends)
            .collect();
        let interfaces = interfaces();
        (0..)
            .map(|i| format!("tap{i}"))
            .find(|candidate| {
                !used.contains(candidate) && !interfaces.iter().any(|(name, _)| name == candidate)
            })
            .expect("finite set of interfaces")
    }

    fn next_mac(&self) -> String {
        let used: HashSet<_> = self
            .vms
            .iter()
            .flat_map(|vm| &vm.bhyve.devices)
            .filter_map(|device| match device {
                BhyveDevice::Network(nic) => Some(nic.mac.to_ascii_lowercase()),
                _ => None,
            })
            .collect();
        std::iter::repeat_with(generate_bhyve_mac)
            .find(|mac| !used.contains(mac))
            .expect("finite set of MAC addresses")
    }

    fn new_vnc_address(&self, vm_dir: &str) -> Option<String> {
        if self.osrel >= 1500509 {
            return Some(format!("unix:{vm_dir}/vnc.sock"));
        }
        let mut used = bhyvemgr_core::sys::freebsd::listening_tcp_ports();
        used.extend(
            self.vms
                .iter()
                .flat_map(|vm| vm.bhyve.devices.iter())
                .filter_map(|device| match device {
                    BhyveDevice::Display(display) => {
                        bhyvemgr_core::sys::freebsd::tcp_port(&display.tcp)
                    }
                    _ => None,
                }),
        );
        bhyvemgr_core::sys::freebsd::free_port(5900, &used).map(|port| format!("127.0.0.1:{port}"))
    }

    fn id_in_use(&self, id: &str) -> bool {
        self.vms.iter().any(|vm| vm.vm_id == id)
            || std::fs::symlink_metadata(Path::new(&self.config.vm_path).join(id)).is_ok()
            || std::fs::symlink_metadata(Path::new("/dev/vmm").join(id)).is_ok()
    }

    fn snapshot_action(&mut self, action: &'static str, input: String) -> Task<Message> {
        let Some(vm) = self.current_vm() else {
            return Task::none();
        };
        if vm.legacy_id() || !self.config.use_zfs || vm.dataset.is_none() || !self.can_command(vm) {
            return Task::none();
        }
        let vm_id = vm.vm_id.clone();
        let argument = if action == "创建" {
            if input.len() > 100
                || (!input.is_empty()
                    && (!input.as_bytes()[0].is_ascii_alphanumeric()
                        || !input
                            .bytes()
                            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))))
            {
                self.status_banner = "快照后缀须以英文字母或数字开头，最多 100 个字符".into();
                return Task::none();
            }
            input
        } else {
            let Some((_, suffix)) = input
                .split_once('@')
                .filter(|_| vm.snapshots.iter().any(|snap| snap.full_name == input))
            else {
                return Task::none();
            };
            suffix.to_owned()
        };
        let vm_path = self.config.vm_path.clone();
        self.begin_vm_write(&vm_id);
        let target = vm_id.clone();
        Task::perform(
            async move {
                let client = daemon_client();
                match action {
                    "创建" => client.zfs_create_snapshot(&vm_id, &argument).await,
                    "回滚" => client.zfs_rollback_snapshot(&vm_id, &argument).await,
                    _ => client.zfs_destroy_snapshot(&vm_id, &argument).await,
                }
                .map_err(|e| e.to_string())?;
                let snapshots = list_vm_snapshots(&vm_path, &vm_id);
                Ok((format!("快照{action}成功"), snapshots))
            },
            move |res| Message::SnapshotOpDone(target.clone(), res),
        )
    }

    pub fn filtered_vms(&self) -> Vec<&VmSession> {
        let q = self.search_query.trim().to_ascii_lowercase();
        self.vms
            .iter()
            .filter(|vm| match self.filter {
                FilterMode::All => true,
                FilterMode::Running => vm.state.is_running(),
                FilterMode::Stopped => !vm.state.is_running(),
            })
            .filter(|vm| {
                if q.is_empty() {
                    return true;
                }
                vm.display_name().to_ascii_lowercase().contains(&q)
                    || vm.vm_id.contains(&q)
                    || vm.meta.system_version.to_ascii_lowercase().contains(&q)
                    || vm.meta.ipaddress.contains(&q)
            })
            .collect()
    }

    pub fn update(&mut self, message: Message) -> Task<Message> {
        let previous_modal = std::mem::discriminant(&self.active_modal);
        let previous_status = self.status_banner.clone();
        let modal_action = matches!(
            &message,
            Message::Wizard(_)
                | Message::WizardDownloadDone(..)
                | Message::WizardCreateDone(_)
                | Message::Settings(_)
                | Message::SettingsSaved(..)
                | Message::ConfirmRename
                | Message::ConfirmDelete
                | Message::ConfirmSnapshot
                | Message::RenameInputChanged(_)
                | Message::ConfirmText(_)
                | Message::ConfirmAddDevice(_)
                | Message::LaunchRdp
                | Message::CopyText(..)
                | Message::ConfigPreviewLoaded(_)
                | Message::CloseModal
                | Message::WindowAction(WindowAction::Close)
                | Message::CloseWindow(_)
                | Message::StopVm(true)
                | Message::DeleteDone(..)
        );
        let task = self.update_inner(message);
        if previous_modal != std::mem::discriminant(&self.active_modal) {
            self.modal_notice = None;
        }
        if modal_action
            && !matches!(self.active_modal, ActiveModal::None)
            && previous_status != self.status_banner
        {
            self.modal_notice = Some(self.status_banner.clone());
        }
        task
    }

    fn update_inner(&mut self, mut message: Message) -> Task<Message> {
        if !message.restrict_text_input() {
            self.status_banner = "此字段仅接受可打印的 ASCII 字符".into();
        }
        let leaving_draft = matches!(&message, Message::SelectVm(id) if self.selected_vm_id.as_ref() != Some(id))
            || matches!(
                &message,
                Message::ReloadVms
                    | Message::StartVm
                    | Message::OpenRenameModal
                    | Message::OpenDeleteConfirm
            );
        if let Some(id) = self
            .selected_vm_id
            .as_ref()
            .filter(|id| leaving_draft && self.drafts.contains_key(*id))
        {
            if matches!(self.vm_jobs.get(id), Some(VmJob::Write(_))) {
                // The write owns its draft until it completes. Selecting a different VM
                // leaves that draft intact and does not change the write's target.
                if !matches!(message, Message::SelectVm(_)) {
                    self.status_banner = "请等待当前虚拟机的操作完成".into();
                    return Task::none();
                }
            } else {
                self.active_modal = ActiveModal::DiscardChanges(id.clone(), Box::new(message));
                return Task::none();
            }
        }
        let edit = match &message {
            Message::MetaTypeChanged(_)
            | Message::MetaVersionChanged(_)
            | Message::MetaDescriptionChanged(_)
            | Message::MetaIp4Changed(_)
            | Message::MetaIp6Changed(_)
            | Message::MetaRdpToggled(_)
            | Message::MetaIpv6Toggled(_) => Some(EditSection::Meta),
            Message::GlobalChanged(..)
            | Message::EditDevice(..)
            | Message::RemoveDevice(_)
            | Message::ConfirmAddDevice(_) => Some(EditSection::Hardware),
            Message::MetaNatToggled(_)
            | Message::MetaPfToggled(_)
            | Message::AddPfRedirect(..)
            | Message::AddPfRule(_)
            | Message::RemovePfRule(..)
            | Message::EditPfField(PfField::External, _) => Some(EditSection::Firewall),
            _ => None,
        };
        let can_edit = match (edit, &message) {
            (Some(EditSection::Firewall), _) | (_, Message::SavePf(_)) => {
                self.current_vm().is_some_and(|vm| self.can_edit_pf(vm))
            }
            (Some(_), _)
            | (_, Message::SaveVmMeta | Message::SaveBhyveConfig | Message::OpenAddDeviceModal) => {
                self.current_vm().is_some_and(|vm| self.can_edit(vm))
            }
            _ => true,
        };
        if !can_edit {
            self.status_banner = "虚拟机配置当前只读".into();
            return Task::none();
        }
        if let Some(section) = edit {
            self.remember_draft(section);
        }
        let vm_action = matches!(
            &message,
            Message::StartVm
                | Message::StopVm(false)
                | Message::OpenRenameModal
                | Message::ConfirmRename
                | Message::OpenDeleteConfirm
                | Message::ConfirmDelete
                | Message::CreateSnapshot
                | Message::RollbackSnapshot(_)
                | Message::DeleteSnapshot(_)
                | Message::RemoveMissing
                | Message::ConfirmSnapshot
        );
        if vm_action && !self.current_vm().is_some_and(|vm| self.can_command(vm)) {
            return Task::none();
        }
        if matches!(&message, Message::Wizard(WizardMsg::Submit))
            && (self.busy || !self.daemon_connected || self.restart_required)
        {
            return Task::none();
        }
        if matches!(
            &message,
            Message::ConfirmDelete | Message::ConfirmRename | Message::RollbackSnapshot(_)
        ) && self.current_vm().is_some_and(|vm| vm.state.is_running())
        {
            self.status_banner = "请先关闭虚拟机".into();
            return Task::none();
        }
        match message {
            Message::Shortcut(keyboard::Event::KeyPressed { key, modifiers, .. }) => {
                use keyboard::key::Named;
                match key.as_ref() {
                    keyboard::Key::Named(Named::Escape) => self.update(Message::CloseModal),
                    keyboard::Key::Named(Named::F5)
                        if matches!(self.active_modal, ActiveModal::None) =>
                    {
                        self.update(Message::ReloadVms)
                    }
                    keyboard::Key::Character("n")
                        if modifiers.control()
                            && matches!(self.active_modal, ActiveModal::None) =>
                    {
                        self.update(Message::OpenCreateWizard)
                    }
                    keyboard::Key::Character("f")
                        if modifiers.control()
                            && matches!(self.active_modal, ActiveModal::None) =>
                    {
                        iced::widget::operation::focus("vm-search")
                    }
                    _ => Task::none(),
                }
            }
            Message::Shortcut(_) => Task::none(),
            Message::Resize(id, size) => {
                self.resize_epoch += 1;
                let epoch = self.resize_epoch;
                window::is_maximized(id)
                    .map(move |maximized| Message::ResizeChecked(epoch, size, maximized))
            }
            Message::ResizeChecked(epoch, size, maximized) => {
                if epoch != self.resize_epoch {
                    return Task::none();
                }
                self.maximized = maximized;
                if !maximized
                    && size.width >= 920.0
                    && size.height >= 620.0
                    && (self.config.window_width != size.width
                        || self.config.window_height != size.height)
                {
                    self.config.window_width = size.width;
                    self.config.window_height = size.height;
                    self.pending_size = true;
                    return self.save_geometry_later();
                }
                Task::none()
            }
            Message::SaveDimensions(epoch) => {
                if epoch != self.geometry_epoch
                    || self.busy
                    || !std::mem::take(&mut self.pending_size)
                {
                    return Task::none();
                }
                self.geometry_timer = None;
                if let Err(error) = self.config.save_window_size() {
                    tracing::warn!(%error, "save window size");
                }
                Task::none()
            }
            Message::CloseWindow(id) => {
                if self.wizard.downloading {
                    self.status_banner = "镜像正在下载；如需退出，请先点击「取消下载」".into();
                    return Task::none();
                }
                if self.busy
                    || self
                        .vm_jobs
                        .values()
                        .any(|job| matches!(job, VmJob::Write(_)))
                {
                    self.status_banner = "请等待保存或存储操作完成后退出".into();
                    return Task::none();
                }
                if self.pending_size {
                    if let Err(error) = self.config.save_window_size() {
                        tracing::warn!(%error, "save window size before closing");
                    }
                }
                window::close(id)
            }
            Message::WindowAction(action) => window::latest().then(move |id| {
                let Some(id) = id else { return Task::none() };
                match action {
                    WindowAction::Drag => window::drag(id),
                    WindowAction::Minimize => window::minimize(id, true),
                    WindowAction::Maximize => window::toggle_maximize(id),
                    WindowAction::Close => Task::done(Message::CloseWindow(id)),
                    WindowAction::Resize(direction) => window::drag_resize(id, direction),
                }
            }),
            Message::DiscardEdits => {
                let ActiveModal::DiscardChanges(id, next) =
                    std::mem::replace(&mut self.active_modal, ActiveModal::None)
                else {
                    return Task::none();
                };
                if self.selected_vm_id.as_ref() != Some(&id) {
                    return Task::none();
                }
                if let Some(draft) = self.drafts.remove(&id) {
                    if let Some(vm) = self.current_vm_mut() {
                        draft.restore(vm);
                    }
                    self.refresh_storage_input();
                }
                self.update(*next)
            }
            Message::ConfirmText(input) => {
                self.confirmed_name = input;
                Task::none()
            }
            Message::RuntimeCleaned(vm_id) => {
                self.vm_jobs.remove(&vm_id);
                self.load_epoch += 1;
                if let Some(vm) = self
                    .vms
                    .iter_mut()
                    .find(|vm| vm.vm_id == vm_id && vm.state == VmState::CleaningUp)
                {
                    vm.state = VmState::Stopped;
                }
                Task::none()
            }
            Message::SystemTheme(theme) => {
                self.system_theme = theme;
                Task::none()
            }
            Message::CycleTheme => {
                if self.busy {
                    return Task::none();
                }
                self.config.theme_mode = match self.config.theme_mode {
                    ThemePreference::System => ThemePreference::Dark,
                    ThemePreference::Dark => ThemePreference::Light,
                    ThemePreference::Light => ThemePreference::System,
                };
                self.status_banner = match self.config.save_theme() {
                    Ok(()) => format!("主题模式切换为: {}", self.config.theme_mode.label_zh()),
                    Err(e) => format!("主题保存失败: {e}"),
                };
                Task::none()
            }
            Message::ConnectResult(res) => {
                match res {
                    Ok(()) => {
                        self.status_banner = "已连接，正在核对虚拟机状态…".into();
                    }
                    Err(e) => {
                        self.daemon_connected = false;
                        self.connecting = false;
                        self.status_banner = format!("离线模式（{e}）");
                    }
                }
                Task::none()
            }
            Message::Connecting => {
                self.connecting = true;
                Task::none()
            }
            Message::Reconciled(epoch, disk_epoch, result) => {
                if epoch != self.reconnect_epoch {
                    return Task::none();
                }
                self.connecting = false;
                match result {
                    Ok(vms) => {
                        self.daemon_connected = true;
                        let reload = if disk_epoch == self.load_epoch {
                            self.load_epoch += 1;
                            self.refresh_vms(vms);
                            Task::none()
                        } else {
                            // A write or newer scan won the race. Keep the current drafts
                            // and get a new disk snapshot rather than applying stale data.
                            self.load_vms()
                        };
                        self.status_banner = format!("已核对 {} 台虚拟机", self.vms.len());
                        let events = std::mem::take(&mut self.buffered_events);
                        let buffered = Task::batch(
                            events
                                .into_iter()
                                .map(|event| self.update(Message::Daemon(event))),
                        );
                        Task::batch([reload, buffered])
                    }
                    Err(error) => {
                        self.status_banner = format!("运行态对账失败：{error}");
                        Task::none()
                    }
                }
            }
            Message::Daemon(ev) => match ev {
                DaemonEvent::Connected => {
                    self.daemon_connected = true;
                    self.status_banner = "已连接 bhyvemgrd".into();
                    Task::none()
                }
                DaemonEvent::Disconnected(reason) => {
                    self.daemon_connected = false;
                    self.connecting = false;
                    self.reconnect_epoch += 1;
                    self.buffered_events.clear();
                    self.status_banner = format!("bhyvemgrd 断开连接: {reason}");
                    Task::none()
                }
                DaemonEvent::Snapshot(entries) => {
                    if self.restart_required {
                        return Task::none();
                    }
                    self.daemon_connected = false;
                    self.connecting = true;
                    self.reconnect_epoch += 1;
                    let epoch = self.reconnect_epoch;
                    let disk_epoch = self.load_epoch;
                    let in_progress = self.vm_jobs.keys().cloned().collect();
                    let cfg = self.config.clone();
                    Task::perform(
                        async move { reconcile(daemon_client(), &cfg, entries, &in_progress).await },
                        move |result| Message::Reconciled(epoch, disk_epoch, result),
                    )
                }
                DaemonEvent::VmStateChanged { vmname, state } => {
                    if !self.daemon_connected {
                        if self.connecting {
                            self.buffered_events
                                .push(DaemonEvent::VmStateChanged { vmname, state });
                        }
                        return Task::none();
                    }
                    let next_state = VmState::from_daemon_str(&state);
                    if let Some(job) = self.vm_jobs.get_mut(&vmname) {
                        if let VmJob::Write(deferred) = job {
                            *deferred = Some(state);
                        }
                        return Task::none();
                    }
                    let mut cleanup_target = None;
                    if let Some(vm) = self.vms.iter_mut().find(|v| v.vm_id == vmname) {
                        // A stop completion already confirmed exit and cleaned runtime state.
                        // A delayed exit event must not overwrite it or trigger a restart.
                        if vm.state == VmState::Stopped && next_state != VmState::Running {
                            return Task::none();
                        }
                        vm.state = next_state;
                        if next_state != VmState::Running {
                            vm.pid = None;
                            if vm.load_error.is_none() {
                                if next_state != VmState::Rebooting {
                                    vm.state = VmState::CleaningUp;
                                }
                                cleanup_target = Some(vm.clone());
                            }
                        }
                        self.status_banner = format!(
                            "{} 状态变更为: {}",
                            vm.display_name(),
                            next_state.label_zh()
                        );
                    }
                    if let Some(vm) = cleanup_target {
                        let cfg = self.config.clone();
                        let vm_id = vm.vm_id.clone();
                        self.vm_jobs.insert(vm_id.clone(), VmJob::Runtime);
                        if next_state == VmState::Rebooting {
                            return Task::perform(
                                async move {
                                    cleanup_vm_runtime(daemon_client(), &cfg, &vm, false).await;
                                    start_vm(daemon_client(), &cfg, &vm, true).await
                                },
                                move |res| Message::StartVmDone(vm_id.clone(), res),
                            );
                        }
                        return Task::perform(
                            async move {
                                cleanup_vm_runtime(daemon_client(), &cfg, &vm, true).await;
                            },
                            move |_| Message::RuntimeCleaned(vm_id.clone()),
                        );
                    }
                    Task::none()
                }
            },
            Message::SearchChanged(q) => {
                self.search_query = q;
                Task::none()
            }
            Message::SetFilter(f) => {
                self.filter = f;
                Task::none()
            }
            Message::SelectVm(id) => {
                if matches!(&self.active_modal, ActiveModal::ForceConfirm(target) if target != &id)
                {
                    self.active_modal = ActiveModal::None;
                    self.confirmed_name.clear();
                }
                self.selected_vm_id = Some(id);
                self.selected_device_idx = Some(0);
                self.refresh_storage_input();
                Task::none()
            }
            Message::SwitchTab(tab) => {
                self.active_tab = tab;
                if tab == DetailTab::Devices {
                    self.bridges = bhyvemgr_core::sys::freebsd::bridge_interfaces();
                }
                Task::none()
            }
            Message::RefreshBridges => {
                self.bridges = bhyvemgr_core::sys::freebsd::bridge_interfaces();
                Task::none()
            }
            Message::ReloadVms => {
                if self.busy {
                    return Task::none();
                }
                self.bridges = bhyvemgr_core::sys::freebsd::bridge_interfaces();
                self.load_vms()
            }
            Message::LoadedVms(epoch, vms, missing) => {
                if epoch != self.load_epoch {
                    return Task::none();
                }
                self.refresh_vms(vms);
                self.status_banner = if missing.is_empty() {
                    format!("已加载 {} 台虚拟机配置", self.vms.len())
                } else {
                    format!(
                        "已加载 {} 台虚拟机；未检测到内核模块 {}",
                        self.vms.len(),
                        missing.join(", ")
                    )
                };
                Task::none()
            }
            Message::StartVm => {
                let Some(vm) = self.current_vm().cloned() else {
                    return Task::none();
                };
                if vm.load_error.is_some() || vm.state.is_running() {
                    return Task::none();
                }
                let cfg = self.config.clone();
                let vm_id = vm.vm_id.clone();
                self.vm_jobs.insert(vm_id.clone(), VmJob::Runtime);
                if let Some(current) = self.current_vm_mut() {
                    current.state = VmState::Starting;
                }
                self.status_banner = format!("正在启动 {}...", vm.display_name());
                Task::perform(
                    async move { start_vm(daemon_client(), &cfg, &vm, false).await },
                    move |res| Message::StartVmDone(vm_id.clone(), res),
                )
            }
            Message::StartVmDone(vm_id, res) => {
                self.vm_jobs.remove(&vm_id);
                self.load_epoch += 1;
                match res {
                    Ok(pid) => {
                        let root = self.config.vm_path.clone();
                        let use_dnsmasq = self.config.use_dnsmasq;
                        if let Some(vm) = self.vms.iter_mut().find(|v| v.vm_id == vm_id) {
                            vm.state = VmState::Running;
                            vm.pid = Some(pid);
                            if use_dnsmasq {
                                let path =
                                    Path::new(&root).join(&vm_id).join(format!("{vm_id}.conf"));
                                if let Ok(meta) = VmMeta::load_from_file(&path, &vm_id) {
                                    vm.meta.ipaddress = meta.ipaddress;
                                    vm.meta.ip6address = meta.ip6address;
                                }
                            }
                            self.status_banner = format!("{} 已启动", vm.display_name());
                        }
                    }
                    Err(e) => {
                        if let Some(vm) = self.vms.iter_mut().find(|v| v.vm_id == vm_id) {
                            vm.state = VmState::Exception;
                        }
                        self.status_banner = format!("启动失败: {e}");
                    }
                }
                Task::none()
            }
            Message::StopVm(force) => {
                let Some(vm) = self.current_vm().cloned() else {
                    return Task::none();
                };
                let vm_id = vm.vm_id.clone();
                if force {
                    if !self.can_force(&vm)
                        || !matches!(&self.active_modal, ActiveModal::ForceConfirm(id) if *id == vm_id)
                    {
                        return Task::none();
                    }
                    self.active_modal = ActiveModal::None;
                    if let Some(VmJob::Stop(escalate)) = self.vm_jobs.get_mut(&vm_id) {
                        if escalate
                            .take()
                            .is_some_and(|sender| sender.send(()).is_ok())
                        {
                            self.status_banner = format!("正在强制关机 {}…", vm.display_name());
                        }
                        return Task::none();
                    }
                } else if vm.state != VmState::Running || vm.load_error.is_some() {
                    return Task::none();
                }
                let cfg = self.config.clone();
                let (escalate, request) = oneshot::channel();
                self.vm_jobs
                    .insert(vm_id.clone(), VmJob::Stop((!force).then_some(escalate)));
                if let Some(current) = self.current_vm_mut() {
                    current.state = VmState::Stopping;
                }
                self.status_banner = format!(
                    "正在{} {}…",
                    if force { "强制关机" } else { "关闭" },
                    vm.display_name()
                );
                Task::perform(
                    async move {
                        stop_vm_with_escalation(daemon_client(), &cfg, &vm, force, async move {
                            if request.await.is_err() {
                                std::future::pending().await
                            }
                        })
                        .await
                    },
                    move |res| Message::StopVmDone(vm_id.clone(), res),
                )
            }
            Message::OpenForceConfirm => {
                if let Some(vm) = self.current_vm().filter(|vm| self.can_force(vm)) {
                    self.active_modal = ActiveModal::ForceConfirm(vm.vm_id.clone());
                    self.confirmed_name.clear();
                }
                Task::none()
            }
            Message::StopVmDone(vm_id, res) => {
                self.vm_jobs.remove(&vm_id);
                if res.is_ok()
                    && matches!(&self.active_modal, ActiveModal::ForceConfirm(id) if id == &vm_id)
                {
                    self.active_modal = ActiveModal::None;
                    self.confirmed_name.clear();
                }
                self.load_epoch += 1;
                match res {
                    Ok(()) => {
                        if let Some(vm) = self.vms.iter_mut().find(|v| v.vm_id == vm_id) {
                            vm.state = VmState::Stopped;
                            vm.pid = None;
                            self.status_banner = format!("{} 已停止", vm.display_name());
                        }
                    }
                    Err(e) => {
                        if let Some(vm) = self
                            .vms
                            .iter_mut()
                            .find(|vm| vm.vm_id == vm_id && vm.state == VmState::Stopping)
                        {
                            vm.state = VmState::Running;
                        }
                        self.status_banner = format!("停止失败: {e}");
                    }
                }
                Task::none()
            }
            Message::LaunchVnc => {
                if let Some(vm) = self.current_vm() {
                    match launch_vnc(&self.config, vm) {
                        Ok(()) => {
                            self.status_banner = format!("已打开 {} 的 VNC 窗口", vm.display_name())
                        }
                        Err(e) => self.status_banner = e,
                    }
                }
                Task::none()
            }
            Message::OpenRdpModal => {
                self.active_modal = ActiveModal::Rdp;
                Task::none()
            }
            Message::RdpUserChanged(u) => {
                self.rdp_state.username = u;
                Task::none()
            }
            Message::RdpPassChanged(p) => {
                self.rdp_state.password = p;
                Task::none()
            }
            Message::RdpResChanged(r) => {
                self.rdp_state.resolution = r;
                Task::none()
            }
            Message::LaunchRdp => {
                let password = std::mem::take(&mut self.rdp_state.password);
                if let Some(vm) = self
                    .current_vm()
                    .filter(|vm| vm.state == VmState::Running && vm.meta.rdp)
                {
                    match launch_rdp(
                        &self.config,
                        vm,
                        &self.rdp_state.username,
                        &password,
                        &self.rdp_state.resolution,
                    ) {
                        Ok(()) => {
                            self.status_banner = format!("已启动 RDP 连接 {}", vm.display_name());
                            self.active_modal = ActiveModal::None;
                        }
                        Err(e) => self.status_banner = e,
                    }
                }
                Task::none()
            }
            Message::CopyText(label, val) => {
                self.status_banner = format!(
                    "已复制到 Wayland 剪贴板：{}",
                    label.trim_end_matches([':', '：'])
                );
                clipboard::write(val)
            }
            Message::MetaTypeChanged(t) => {
                if let Some(vm) = self.current_vm_mut() {
                    vm.meta.system_type = t;
                    vm.meta.system_version = t.versions()[0].to_string();
                }
                Task::none()
            }
            Message::MetaVersionChanged(v) => {
                if let Some(vm) = self.current_vm_mut() {
                    vm.meta.system_version = v;
                }
                Task::none()
            }
            Message::MetaDescriptionChanged(d) => {
                if let Some(vm) = self.current_vm_mut() {
                    vm.meta.description = d;
                }
                Task::none()
            }
            Message::MetaIp4Changed(ip) => {
                if let Some(vm) = self.current_vm_mut() {
                    vm.meta.ipaddress = ip;
                }
                Task::none()
            }
            Message::MetaIp6Changed(ip) => {
                if let Some(vm) = self.current_vm_mut() {
                    vm.meta.ip6address = ip;
                }
                Task::none()
            }
            Message::MetaRdpToggled(b) => {
                if let Some(vm) = self.current_vm_mut() {
                    vm.meta.rdp = b;
                }
                Task::none()
            }
            Message::MetaIpv6Toggled(b) => {
                if let Some(vm) = self.current_vm_mut() {
                    vm.meta.ipv6 = b;
                }
                Task::none()
            }
            Message::MetaNatToggled(b) => {
                if let Some(vm) = self.current_vm_mut() {
                    vm.meta.nat = b;
                }
                Task::none()
            }
            Message::MetaPfToggled(b) => {
                if let Some(vm) = self.current_vm_mut() {
                    vm.meta.pf = b;
                }
                Task::none()
            }
            Message::SaveVmMeta => {
                let vm_path = self.config.vm_path.clone();
                if let Some(vm) = self.current_vm() {
                    if (!vm.meta.ipaddress.is_empty()
                        && vm.meta.ipaddress.parse::<std::net::Ipv4Addr>().is_err())
                        || (!vm.meta.ip6address.is_empty()
                            && vm.meta.ip6address.parse::<std::net::Ipv6Addr>().is_err())
                    {
                        self.status_banner = "请输入有效的 IPv4 / IPv6 地址".into();
                        return Task::none();
                    }
                    let path = Path::new(&vm_path)
                        .join(&vm.vm_id)
                        .join(format!("{}.conf", vm.vm_id));
                    let id = vm.vm_id.clone();
                    let mut meta = vm.meta.clone();
                    if let Some((nat, pf, _)) = self
                        .drafts
                        .get(&id)
                        .and_then(|draft| draft.firewall.as_ref())
                    {
                        (meta.nat, meta.pf) = (*nat, *pf);
                    }
                    match meta.save_to_file(&path) {
                        Ok(()) => {
                            self.status_banner = format!("已保存 {id}.conf");
                            self.clear_draft(&id, EditSection::Meta);
                            self.load_epoch += 1;
                        }
                        Err(e) => self.status_banner = format!("保存失败: {e}"),
                    }
                }
                Task::none()
            }
            Message::GlobalChanged(k, v) => {
                let old_firmware = cfg!(target_arch = "x86_64") && self.osrel < 1500023;
                let root = self.config.vm_path.clone();
                let enable_tpm = k == "tpm.type" && v == "swtpm";
                if enable_tpm && (!self.tools.tpm || self.osrel < 1403000) {
                    return Task::none();
                }
                if let Some(vm) = self.current_vm_mut() {
                    if matches!(k.as_str(), "bootrom" | "bootvars") {
                        vm.bhyve.set_firmware(&k, v, old_firmware);
                    } else {
                        let reset_tpm = k == "tpm.type" && v != vm.bhyve.get_global("tpm.type");
                        vm.bhyve.set_global(&k, v);
                        if reset_tpm {
                            vm.bhyve.set_global("tpm.path", "");
                            vm.bhyve.set_global("tpm.version", "");
                            if enable_tpm {
                                vm.bhyve.set_global(
                                    "tpm.path",
                                    format!("{root}/{}/tpm/swtpm.sock", vm.vm_id),
                                );
                                vm.bhyve.set_global("tpm.version", "2.0");
                            }
                        }
                    }
                }
                Task::none()
            }
            Message::ToggleComputeAdvanced => {
                self.show_compute_advanced = !self.show_compute_advanced;
                Task::none()
            }
            Message::SaveBhyveConfig => {
                if let Some(mut vm) = self.current_vm().cloned() {
                    if let Some(draft) = self.drafts.get(&vm.vm_id) {
                        if let Err(error) = draft.inputs.apply(&mut vm.bhyve) {
                            self.status_banner = error;
                            return Task::none();
                        }
                    }
                    if !vm.bhyve.cpu_topology().is_some_and(|(cpus, product)| {
                        u64::from(cpus) == product && (self.max_cpus == 0 || cpus <= self.max_cpus)
                    }) {
                        self.status_banner =
                            "vCPU 必须等于 sockets × cores × threads，且不超过宿主机 CPU 数".into();
                        return Task::none();
                    }
                    if !memory_bytes(&vm.bhyve.get_global("memory.size")).is_some_and(|size| {
                        size >= (256 << 20) && (self.max_memory == 0 || size <= self.max_memory)
                    }) {
                        self.status_banner = "内存格式为 M/G，须在 256 MiB 与宿主机内存之间".into();
                        return Task::none();
                    }
                    for key in ["bootrom", "bootvars"] {
                        let value = vm
                            .bhyve
                            .firmware(key, cfg!(target_arch = "x86_64") && self.osrel < 1500023);
                        if !value.is_empty() && !Path::new(&value).is_file() {
                            self.status_banner = format!("{key} 文件不存在：{value}");
                            return Task::none();
                        }
                    }
                    for device in &vm.bhyve.devices {
                        if let BhyveDevice::Network(nic) = device {
                            if let NetworkAttachment::Bridged(bridge) = &nic.attachment {
                                if !self.bridges.contains(bridge) {
                                    self.status_banner = format!("请选择存在的目标网桥：{bridge}");
                                    return Task::none();
                                }
                            }
                        }
                    }
                    let config = self.config.clone();
                    let id = vm.vm_id.clone();
                    self.begin_vm_write(&id);
                    return Task::perform(
                        async move {
                            save_hardware(daemon_client(), &config, &vm)
                                .await
                                .map(|()| vm.bhyve)
                        },
                        move |result| Message::HardwareSaved(id.clone(), result),
                    );
                }
                Task::none()
            }
            Message::HardwareSaved(id, result) => {
                match result {
                    Ok(config) => {
                        if let Some(vm) = self.vms.iter_mut().find(|vm| vm.vm_id == id) {
                            vm.bhyve = config;
                        }
                        self.status_banner = "已保存 bhyve_config.conf".into();
                        self.clear_draft(&id, EditSection::Hardware);
                        self.refresh_storage_input();
                    }
                    Err(error) => {
                        self.status_banner = format!("保存 bhyve_config.conf 失败：{error}")
                    }
                }
                self.finish_vm_write(&id)
            }
            Message::SelectDevice(idx) => {
                self.selected_device_idx = Some(idx);
                self.refresh_storage_input();
                Task::none()
            }
            Message::EditDevice(idx, field_msg) => {
                let storage_path_changed = matches!(
                    field_msg,
                    DeviceFieldMsg::Path(_) | DeviceFieldMsg::StorageController(_)
                );
                if let Some(vm) = self.current_vm_mut() {
                    let draft_input = match &field_msg {
                        DeviceFieldMsg::PciSlot(input) => Some(("PCI", input)),
                        DeviceFieldMsg::StorageSize(input) => Some(("容量", input)),
                        DeviceFieldMsg::Text(
                            key @ ("nmrr" | "maxq" | "qsz" | "ioslots" | "sectsz" | "eui64" | "ram"
                            | "mtu"),
                            input,
                        ) => Some((*key, input)),
                        _ => None,
                    };
                    if let Some((field, input)) = draft_input {
                        let id = vm.vm_id.clone();
                        if let Some(draft) = self.drafts.get_mut(&id) {
                            draft.inputs.put(idx, field, input.clone());
                        }
                        return Task::none();
                    }
                    if matches!(vm.bhyve.devices.get(idx), Some(BhyveDevice::Lpc(_))) {
                        if let DeviceFieldMsg::Text(
                            key @ ("com1" | "com2" | "com3" | "com4" | "fwcfg"),
                            val,
                        ) = &field_msg
                        {
                            let global = if *key == "fwcfg" {
                                "lpc.fwcfg".into()
                            } else {
                                format!("lpc.{key}.path")
                            };
                            if val.is_empty() {
                                vm.bhyve.extra_raw.remove(&global);
                            } else {
                                vm.bhyve.extra_raw.insert(global, val.clone());
                            }
                        }
                    }
                    if let Some(dev) = vm.bhyve.devices.get_mut(idx) {
                        match field_msg {
                            DeviceFieldMsg::PciSlot(_) => unreachable!(),
                            DeviceFieldMsg::StorageController(c) => {
                                if let BhyveDevice::Storage(s) = dev {
                                    s.controller = c;
                                }
                            }
                            DeviceFieldMsg::StorageSize(_) => unreachable!(),
                            DeviceFieldMsg::NetworkAttachment(attachment) => {
                                if let BhyveDevice::Network(n) = dev {
                                    n.attachment = attachment;
                                }
                            }
                            DeviceFieldMsg::NetworkModel(m) => {
                                if let BhyveDevice::Network(n) = dev {
                                    n.model = m;
                                }
                            }
                            DeviceFieldMsg::Path(p) => match dev {
                                BhyveDevice::Storage(s) => s.path = p,
                                BhyveDevice::Console(c) => c.path = p,
                                BhyveDevice::ShareFolder(s) => s.path = p,
                                BhyveDevice::Input(i) => i.path = p,
                                _ => {}
                            },
                            DeviceFieldMsg::Text(key, val) => match dev {
                                BhyveDevice::Storage(s) => match key {
                                    "ser" => s.ser = val,
                                    "sectorsize" => s.sectorsize = val,
                                    "model" => s.model = val,
                                    "rev" => s.rev = val,
                                    "dsm" => s.dsm = val,
                                    _ => {}
                                },
                                BhyveDevice::Network(n) => match key {
                                    "backend" => n.backend = val,
                                    "mac" => n.mac = val,
                                    _ => {}
                                },
                                BhyveDevice::Display(d) => match key {
                                    "tcp" => d.tcp = val,
                                    "password" => d.password = val,
                                    "vga" => d.vga = val,
                                    "resolution" => {
                                        if let Some((w, h)) = val.split_once('x') {
                                            d.width = w.parse().unwrap_or(1280);
                                            d.height = h.parse().unwrap_or(720);
                                        }
                                    }
                                    _ => {}
                                },
                                BhyveDevice::Lpc(l) => match key {
                                    "com1" => l.com1 = val,
                                    "com2" => l.com2 = val,
                                    "com3" => l.com3 = val,
                                    "com4" => l.com4 = val,
                                    "fwcfg" => l.fwcfg = val,
                                    _ => {}
                                },
                                BhyveDevice::Console(c) if key == "name" => c.name = val,
                                BhyveDevice::ShareFolder(s) if key == "sharename" => {
                                    s.sharename = val
                                }
                                BhyveDevice::Passthru(p) if key == "pptdev" => p.pptdev = val,
                                BhyveDevice::Audio(a) => match key {
                                    "play" => a.play = val,
                                    "rec" => a.rec = val,
                                    _ => {}
                                },
                                BhyveDevice::UsbXhci(u) if key == "slot_device" => {
                                    u.slot_device = val
                                }
                                _ => {}
                            },
                            DeviceFieldMsg::Flag(key, b) => match dev {
                                BhyveDevice::Storage(s) => match key {
                                    "nocache" => s.nocache = b,
                                    "nodelete" => s.nodelete = b,
                                    "sync" => s.sync = b,
                                    "direct" => s.direct = b,
                                    "ro" => s.ro = b,
                                    _ => {}
                                },
                                BhyveDevice::Display(d) if key == "wait" => d.wait_vnc = b,
                                BhyveDevice::ShareFolder(s) if key == "ro" => s.ro = b,
                                _ => {}
                            },
                        }
                    }
                }
                if storage_path_changed {
                    self.refresh_storage_input();
                }
                Task::none()
            }
            Message::RemoveDevice(idx) => {
                if let Some(vm) = self.current_vm_mut() {
                    if vm.bhyve.devices.get(idx).is_some_and(|device| {
                        !matches!(device.kind(), DeviceKind::Hostbridge | DeviceKind::Lpc)
                    }) {
                        vm.bhyve.remove_device(idx);
                        let id = vm.vm_id.clone();
                        if let Some(draft) = self.drafts.get_mut(&id) {
                            draft.inputs.remove_device(idx);
                        }
                        self.selected_device_idx = Some(0);
                    }
                }
                self.refresh_storage_input();
                Task::none()
            }
            Message::OpenAddDeviceModal => {
                self.active_modal = ActiveModal::AddDevice;
                Task::none()
            }
            Message::ConfirmAddDevice(kind) => {
                let vm_path = self.config.vm_path.clone();
                let tap = self.next_tap();
                let mac = self.next_mac();
                let vnc = self
                    .current_vm()
                    .and_then(|vm| self.new_vnc_address(&format!("{vm_path}/{}", vm.vm_id)));
                if let Some(vm) = self.current_vm_mut() {
                    if !cfg!(target_arch = "x86_64")
                        && matches!(kind, DeviceKind::Display | DeviceKind::Lpc)
                    {
                        return Task::none();
                    }
                    if matches!(kind, DeviceKind::Display) && vnc.is_none() {
                        self.status_banner = "没有可用的 VNC 端口".into();
                        return Task::none();
                    }
                    if matches!(
                        kind,
                        DeviceKind::Display | DeviceKind::UsbXhci | DeviceKind::Rng
                    ) && vm.bhyve.devices.iter().any(|d| d.kind() == kind)
                    {
                        self.status_banner = "此设备每台虚拟机只能添加一个".into();
                        return Task::none();
                    }
                    let slot = match kind {
                        DeviceKind::Hostbridge => Some(PciSlot::new(0, 0, 0)),
                        DeviceKind::Lpc => Some(PciSlot::new(0, 31, 0)),
                        DeviceKind::Display => Some(PciSlot::new(0, 29, 0)),
                        DeviceKind::UsbXhci => Some(PciSlot::new(0, 30, 0)),
                        DeviceKind::Storage => vm.allocate_next_pci_slot(3),
                        DeviceKind::Network => vm.allocate_next_pci_slot(10),
                        DeviceKind::Passthru => vm.allocate_next_pci_slot(14),
                        DeviceKind::Audio => vm.allocate_next_pci_slot(18),
                        DeviceKind::Input => vm.allocate_next_pci_slot(19),
                        DeviceKind::Rng => vm.allocate_next_pci_slot(20),
                        DeviceKind::Console => vm.allocate_next_pci_slot(21),
                        DeviceKind::ShareFolder => vm.allocate_next_pci_slot(22),
                    };
                    let Some(slot) = slot.filter(|slot| !vm.bhyve.slot_in_use(slot)) else {
                        self.status_banner = "此设备没有可用 PCI 槽位".into();
                        return Task::none();
                    };
                    let vm_id = vm.vm_id.clone();
                    let dev = match kind {
                        DeviceKind::Hostbridge => BhyveDevice::Hostbridge {
                            pci: PciSlot::new(0, 0, 0),
                            kind: HostbridgeKind::Hostbridge,
                        },
                        DeviceKind::Storage => {
                            let path = (0..).map(|n| format!("{vm_path}/{vm_id}/disk{n}.img"))
                                .find(|path| !Path::new(path).exists() && !vm.bhyve.devices.iter().any(|device| {
                                    matches!(device, BhyveDevice::Storage(disk) if disk.path == *path)
                                })).expect("a finite number of disks");
                            BhyveDevice::Storage(StorageDevice {
                                pci: slot,
                                path,
                                ..Default::default()
                            })
                        }
                        DeviceKind::Network => BhyveDevice::Network(NetworkDevice {
                            pci: slot,
                            model: NetworkModel::VirtioNet,
                            attachment: NetworkAttachment::Auto,
                            backend: tap,
                            mac,
                            mtu: 1500,
                        }),
                        DeviceKind::Display => BhyveDevice::Display(DisplayDevice {
                            pci: slot,
                            tcp: vnc.unwrap_or_default(),
                            width: 1280,
                            height: 720,
                            vga: "off".into(),
                            wait_vnc: false,
                            password: String::new(),
                        }),
                        DeviceKind::Console => {
                            let used: HashSet<_> = vm
                                .bhyve
                                .devices
                                .iter()
                                .filter_map(|dev| match dev {
                                    BhyveDevice::Console(c) => Some(c.name.as_str()),
                                    _ => None,
                                })
                                .collect();
                            let name = (0..)
                                .map(|n| format!("vtcon{n}"))
                                .find(|n| !used.contains(n.as_str()))
                                .unwrap();
                            BhyveDevice::Console(ConsoleDevice {
                                pci: slot,
                                path: format!("{vm_path}/{vm_id}/vtcon/{name}"),
                                name,
                                port: 0,
                            })
                        }
                        DeviceKind::Lpc => BhyveDevice::Lpc(LpcDevice {
                            pci: PciSlot::new(0, 31, 0),
                            bootrom: String::new(),
                            bootvars: String::new(),
                            com1: format!("/dev/nmdm-{vm_id}.1A"),
                            com2: String::new(),
                            com3: String::new(),
                            com4: String::new(),
                            fwcfg: "bhyve".into(),
                            pctestdev: false,
                        }),
                        DeviceKind::ShareFolder => BhyveDevice::ShareFolder(ShareDevice {
                            pci: slot,
                            sharename: "shared".into(),
                            path: "/tmp".into(),
                            ro: false,
                        }),
                        DeviceKind::Passthru => BhyveDevice::Passthru(PassthruDevice {
                            pci: slot,
                            bus: 1,
                            slot: 0,
                            func: 0,
                            pptdev: "1/0/0".into(),
                            rom: String::new(),
                        }),
                        DeviceKind::Audio => BhyveDevice::Audio(AudioDevice {
                            pci: slot,
                            play: "/dev/dsp0".into(),
                            rec: "/dev/dsp0".into(),
                        }),
                        DeviceKind::Input => BhyveDevice::Input(InputDevice {
                            pci: slot,
                            path: "/dev/input/event0".into(),
                        }),
                        DeviceKind::UsbXhci => BhyveDevice::UsbXhci(UsbDevice {
                            pci: slot,
                            slot: 1,
                            slot_device: "tablet".into(),
                        }),
                        DeviceKind::Rng => BhyveDevice::Rng { pci: slot },
                    };
                    vm.bhyve.devices.push(dev);
                    self.selected_device_idx = Some(vm.bhyve.devices.len() - 1);
                }
                self.refresh_storage_input();
                self.active_modal = ActiveModal::None;
                Task::none()
            }
            Message::SnapshotSuffixChanged(s) => {
                self.snapshot_suffix = s;
                Task::none()
            }
            Message::CreateSnapshot => {
                self.snapshot_action("创建", self.snapshot_suffix.trim().to_owned())
            }
            Message::RollbackSnapshot(snap) => {
                self.active_modal = ActiveModal::SnapshotConfirm(snap, true);
                Task::none()
            }
            Message::DeleteSnapshot(snap) => {
                self.active_modal = ActiveModal::SnapshotConfirm(snap, false);
                Task::none()
            }
            Message::ConfirmSnapshot => {
                let ActiveModal::SnapshotConfirm(snap, rollback) = &self.active_modal else {
                    return Task::none();
                };
                if *rollback
                    && self
                        .current_vm()
                        .is_some_and(|vm| check_vm_pid(&self.config, &vm.vm_id).is_some())
                {
                    self.status_banner = "请先关闭虚拟机".into();
                    return Task::none();
                }
                let (action, snap) = (if *rollback { "回滚" } else { "删除" }, snap.clone());
                self.active_modal = ActiveModal::None;
                self.snapshot_action(action, snap)
            }
            Message::SnapshotOpDone(id, res) => {
                match res {
                    Ok((msg, snapshots)) => {
                        self.status_banner = msg;
                        if let Some(vm) = self.vms.iter_mut().find(|vm| vm.vm_id == id) {
                            vm.snapshots = snapshots;
                        }
                    }
                    Err(e) => self.status_banner = format!("快照操作失败: {e}"),
                }
                self.finish_vm_write(&id)
            }
            Message::EditPfField(field, value) => {
                if matches!(field, PfField::External) {
                    if let Some(vm) = self.current_vm_mut() {
                        vm.pf_rules.external_interface = Some(value);
                    }
                } else {
                    *match field {
                        PfField::Interface => &mut self.pf_editor.interface,
                        PfField::Family => &mut self.pf_editor.family,
                        PfField::Protocol => &mut self.pf_editor.protocol,
                        PfField::Host => &mut self.pf_editor.host,
                        PfField::Port => &mut self.pf_editor.port,
                        PfField::TargetPort => &mut self.pf_editor.target,
                        PfField::External => unreachable!(),
                    } = value;
                }
                Task::none()
            }
            Message::AddPfRule(list) => {
                let editor = self.pf_editor.clone();
                let Some(vm) = self.current_vm_mut() else {
                    return Task::none();
                };
                if editor.family == "inet6"
                    && vm.meta.ip6address.parse::<std::net::Ipv6Addr>().is_err()
                {
                    self.status_banner = "请先为虚拟机配置 IPv6".into();
                    return Task::none();
                }
                if list == RuleList::Redirect {
                    let rule = editor.redirect();
                    if !rule.valid() {
                        self.status_banner = "请检查协议、地址和端口".into();
                        return Task::none();
                    }
                    vm.pf_rules.redirect.push(rule);
                } else {
                    let rule = editor.filter();
                    if !rule.valid() {
                        self.status_banner = "请检查接口、协议、地址和端口".into();
                        return Task::none();
                    }
                    let list = if list == RuleList::Inbound {
                        &mut vm.pf_rules.inbound
                    } else {
                        &mut vm.pf_rules.outbound
                    };
                    list.push(rule);
                }
                vm.meta.pf = true;
                Task::none()
            }
            Message::AddPfRedirect(port, target) => {
                let rule = PfRedirectRule {
                    af: "inet".into(),
                    proto: "tcp".into(),
                    src: "any".into(),
                    host_port: port,
                    vm_port: target,
                };
                if rule.valid() {
                    if let Some(vm) = self.current_vm_mut() {
                        vm.meta.pf = true;
                        if !vm.pf_rules.redirect.contains(&rule) {
                            vm.pf_rules.redirect.push(rule);
                        }
                    }
                }
                Task::none()
            }
            Message::RemovePfRule(list, index) => {
                if let Some(vm) = self.current_vm_mut() {
                    match list {
                        RuleList::Inbound if index < vm.pf_rules.inbound.len() => {
                            vm.pf_rules.inbound.remove(index);
                        }
                        RuleList::Outbound if index < vm.pf_rules.outbound.len() => {
                            vm.pf_rules.outbound.remove(index);
                        }
                        RuleList::Redirect if index < vm.pf_rules.redirect.len() => {
                            vm.pf_rules.redirect.remove(index);
                        }
                        _ => {}
                    }
                }
                Task::none()
            }
            Message::SavePf(apply) => {
                let Some(vm) = self.current_vm().cloned() else {
                    return Task::none();
                };
                let cfg = self.config.clone();
                if vm.legacy_id() || !cfg.use_pf || vm.state.is_transition() {
                    return Task::none();
                }
                let id = vm.vm_id.clone();
                if self
                    .drafts
                    .get(&id)
                    .and_then(|draft| draft.meta.as_ref())
                    .is_some_and(|original| {
                        (original.ipaddress.as_str(), original.ip6address.as_str())
                            != (vm.meta.ipaddress.as_str(), vm.meta.ip6address.as_str())
                    })
                {
                    self.status_banner = "请先保存概览页中的 IP 地址".into();
                    return Task::none();
                }
                self.begin_vm_write(&id);
                Task::perform(
                    async move {
                        bhyvemgr_core::sys::firewall::save(daemon_client(), &cfg, &vm, apply).await
                    },
                    move |result| Message::PfOpDone(id.clone(), result),
                )
            }
            Message::PfOpDone(id, result) => {
                match result {
                    Ok(()) => {
                        self.clear_draft(&id, EditSection::Firewall);
                        self.status_banner = "PF 规则已保存".into();
                    }
                    Err(error) => self.status_banner = format!("保存 PF 规则失败：{error}"),
                }
                self.finish_vm_write(&id)
            }
            Message::OpenRenameModal => {
                if let Some(vm) = self.current_vm() {
                    self.active_modal = ActiveModal::Rename(vm.display_name());
                }
                Task::none()
            }
            Message::RenameInputChanged(s) => {
                if matches!(self.active_modal, ActiveModal::Rename(_)) {
                    self.active_modal = ActiveModal::Rename(s);
                }
                Task::none()
            }
            Message::ConfirmRename => {
                let ActiveModal::Rename(new_raw) = self.active_modal.clone() else {
                    return Task::none();
                };
                let Some(vm) = self.current_vm().cloned() else {
                    return Task::none();
                };
                let cfg = self.config.clone();
                let id = vm.vm_id.clone();
                self.begin_vm_write(&id);
                self.active_modal = ActiveModal::None;
                Task::perform(
                    async move { rename_vm(daemon_client(), &cfg, &vm, &new_raw).await },
                    move |result| Message::RenameDone(id.clone(), result),
                )
            }
            Message::RenameDone(id, result) => {
                let pending = self.finish_vm_write(&id);
                match result {
                    Ok((new_id, display_name)) => {
                        if self.selected_vm_id.as_ref() == Some(&id) {
                            self.selected_vm_id = Some(new_id);
                        }
                        self.status_banner = format!("已重命名为 {display_name}");
                        Task::batch([pending, self.load_vms()])
                    }
                    Err(error) => {
                        self.status_banner = format!("重命名失败：{error}");
                        pending
                    }
                }
            }
            Message::OpenDeleteConfirm => {
                self.confirmed_name.clear();
                self.active_modal = ActiveModal::DeleteConfirm(false);
                Task::none()
            }
            Message::ConfirmDelete => {
                let ActiveModal::DeleteConfirm(force) = self.active_modal else {
                    return Task::none();
                };
                let Some(vm) = self.current_vm().cloned() else {
                    return Task::none();
                };
                if vm.legacy_id()
                    || vm.load_error.is_some()
                    || self.confirmed_name != vm.display_name()
                {
                    return Task::none();
                }
                let cfg = self.config.clone();
                let id = vm.vm_id.clone();
                self.begin_vm_write(&id);
                self.active_modal = ActiveModal::None;
                let target = id.clone();
                Task::perform(
                    async move { delete_vm_with_force(daemon_client(), &cfg, &target, force).await },
                    move |result| Message::DeleteDone(id.clone(), !force, result),
                )
            }
            Message::RemoveMissing => {
                let Some(vm) = self.current_vm().filter(|vm| vm.load_error.is_some()) else {
                    return Task::none();
                };
                let id = vm.vm_id.clone();
                let cfg = self.config.clone();
                self.begin_vm_write(&id);
                let target = id.clone();
                Task::perform(
                    async move { remove_missing(daemon_client(), &cfg, &target).await },
                    move |result| Message::DeleteDone(id.clone(), false, result),
                )
            }
            Message::DeleteDone(id, retry, result) => {
                match result {
                    Ok(()) => {
                        self.vms.retain(|vm| vm.vm_id != id);
                        self.drafts.remove(&id);
                        if self.selected_vm_id.as_ref() == Some(&id) {
                            self.selected_vm_id = self.vms.first().map(|vm| vm.vm_id.clone());
                            self.selected_device_idx = Some(0);
                            self.refresh_storage_input();
                        }
                        self.status_banner = format!("已删除虚拟机 {id}");
                    }
                    Err(error) => {
                        if retry
                            && self.selected_vm_id.as_ref() == Some(&id)
                            && matches!(self.active_modal, ActiveModal::None)
                            && error.contains("执行 zfs.destroy 失败")
                        {
                            self.confirmed_name.clear();
                            self.active_modal = ActiveModal::DeleteConfirm(true);
                        }
                        self.status_banner = format!("删除失败：{error}");
                    }
                }
                self.finish_vm_write(&id)
            }
            Message::OpenCreateWizard => {
                if self.busy
                    || !self.tools.firmware
                    || !self.daemon_connected
                    || self.restart_required
                {
                    return Task::none();
                }
                self.bridges = bhyvemgr_core::sys::freebsd::bridge_interfaces();
                self.wizard = CreateWizardState::default();
                self.active_modal = ActiveModal::CreateWizard;
                Task::none()
            }
            Message::Wizard(_) if !matches!(self.active_modal, ActiveModal::CreateWizard) => {
                Task::none()
            }
            Message::Wizard(wmsg) => match wmsg {
                WizardMsg::Prev => {
                    if self.wizard.step > 1 {
                        self.wizard.step -= 1;
                    }
                    Task::none()
                }
                WizardMsg::Next => {
                    if self.wizard.step < 3 {
                        self.wizard.step += 1;
                    }
                    Task::none()
                }
                WizardMsg::RawName(s) => {
                    self.wizard.raw_name = s.to_ascii_uppercase();
                    Task::none()
                }
                WizardMsg::Description(s) => {
                    self.wizard.description = s;
                    Task::none()
                }
                WizardMsg::SystemType(t) => {
                    self.wizard.system_type = t;
                    self.wizard.system_version = t.versions()[0].to_string();
                    Task::none()
                }
                WizardMsg::SystemVersion(v) => {
                    self.wizard.system_version = v;
                    Task::none()
                }
                WizardMsg::DiskMode(m) => {
                    self.wizard.disk_mode = m;
                    Task::none()
                }
                WizardMsg::MemoryMb(s) => {
                    self.wizard.memory_mb = s;
                    Task::none()
                }
                WizardMsg::Cpus(s) => {
                    self.wizard.cpus = s;
                    Task::none()
                }
                WizardMsg::DiskController(c) => {
                    self.wizard.disk_controller = c;
                    Task::none()
                }
                WizardMsg::DiskSizeGb(s) => {
                    self.wizard.disk_size_gb = s;
                    Task::none()
                }
                WizardMsg::Storage(backend) => {
                    self.wizard.storage = backend;
                    Task::none()
                }
                WizardMsg::IsoPath(s) => {
                    self.wizard.iso_path = s;
                    Task::none()
                }
                WizardMsg::Framebuffer(b) => {
                    self.wizard.framebuffer = b;
                    Task::none()
                }
                WizardMsg::WaitVnc(b) => {
                    self.wizard.wait_vnc = b;
                    Task::none()
                }
                WizardMsg::UefiBootvars(b) => {
                    self.wizard.uefi_bootvars = b;
                    Task::none()
                }
                WizardMsg::NetworkAttachment(attachment) => {
                    self.wizard.network_attachment = attachment;
                    Task::none()
                }
                WizardMsg::UseIpv6(b) => {
                    self.wizard.use_ipv6 = b;
                    Task::none()
                }
                WizardMsg::ImageUrl(s) => {
                    self.wizard.image_url = s;
                    Task::none()
                }
                WizardMsg::ImageFile(s) => {
                    self.wizard.image_file = s;
                    Task::none()
                }
                WizardMsg::Checksum(value) => {
                    self.wizard.checksum = value;
                    Task::none()
                }
                WizardMsg::CiDirectory(value) => {
                    self.wizard.ci_dir = value;
                    Task::none()
                }
                WizardMsg::CancelDownload => {
                    self.download = None;
                    self.wizard.downloading = false;
                    self.wizard.progress = None;
                    self.status_banner = "已取消镜像下载".into();
                    Task::none()
                }
                WizardMsg::DownloadImage => {
                    if self.wizard.downloading {
                        return Task::none();
                    }
                    let url = self.wizard.image_url.trim().to_owned();
                    let dir = Path::new(&self.config.cloudvm_images_path).to_path_buf();
                    let qemu = self.config.qemu_img_cmd.clone();
                    let checksum = self.wizard.checksum.clone();
                    let id = Uuid::new_v4();
                    self.wizard.downloading = true;
                    self.wizard.progress = None;
                    let (task, handle) = Task::run(
                        stream::channel(8, async move |mut sender| {
                            let result = download_and_convert_image(
                                &url,
                                &dir,
                                &qemu,
                                &checksum,
                                |done, total| {
                                    let _ = sender
                                        .try_send(Message::WizardDownloadProgress(id, done, total));
                                },
                            )
                            .await;
                            let _ = sender.send(Message::WizardDownloadDone(id, result)).await;
                        }),
                        |message| message,
                    )
                    .abortable();
                    self.download = Some((id, handle.abort_on_drop()));
                    task
                }
                WizardMsg::CiMode(m) => {
                    self.wizard.ci_mode = m;
                    Task::none()
                }
                WizardMsg::CiUsername(s) => {
                    self.wizard.ci_username = s;
                    Task::none()
                }
                WizardMsg::CiSshKey(s) => {
                    self.wizard.ci_ssh_key = s;
                    Task::none()
                }
                WizardMsg::CiSudo(b) => {
                    self.wizard.ci_sudo = b;
                    Task::none()
                }
                WizardMsg::CiDoas(b) => {
                    self.wizard.ci_doas = b;
                    Task::none()
                }
                WizardMsg::CiStaticIpv4(b) => {
                    self.wizard.ci_static_ipv4 = b;
                    Task::none()
                }
                WizardMsg::CiIpv4Cidr(s) => {
                    self.wizard.ci_ipv4_cidr = s;
                    Task::none()
                }
                WizardMsg::CiGw4(s) => {
                    self.wizard.ci_gw4 = s;
                    Task::none()
                }
                WizardMsg::CiDns4(s) => {
                    self.wizard.ci_dns4 = s;
                    Task::none()
                }
                WizardMsg::Submit => {
                    if self.wizard.downloading {
                        return Task::none();
                    }
                    let (vm_id, display_name) = match normalize_vm_names(&self.wizard.raw_name) {
                        Ok(pair) => pair,
                        Err(e) => {
                            self.status_banner = e;
                            return Task::none();
                        }
                    };
                    if self.id_in_use(&vm_id) {
                        let suggestion = suggest_id(&vm_id, |id| self.id_in_use(id));
                        self.status_banner = format!("底层标识 {vm_id} 已存在；建议 {suggestion}");
                        return Task::none();
                    }
                    let cfg = self.config.clone();
                    let w = self.wizard.clone();
                    if let NetworkAttachment::Bridged(bridge) = &w.network_attachment {
                        if !self.bridges.contains(bridge) {
                            self.status_banner = format!("请选择存在的目标网桥：{bridge}");
                            return Task::none();
                        }
                    }
                    let vm_dir = format!("{}/{}", cfg.vm_path, vm_id);
                    let vm_uuid = Uuid::new_v4().to_string();
                    let (Ok(cpus_num), Ok(mem_mb)) =
                        (w.cpus.parse::<u32>(), w.memory_mb.parse::<u32>())
                    else {
                        self.status_banner = "请输入有效的 vCPU 和内存大小".into();
                        return Task::none();
                    };
                    if cpus_num == 0
                        || mem_mb < 256
                        || (self.max_cpus != 0 && cpus_num > self.max_cpus)
                        || (self.max_memory != 0 && (u64::from(mem_mb) << 20) > self.max_memory)
                    {
                        self.status_banner =
                            "至少需要 1 个 vCPU 和 256 MiB 内存，且不能超过宿主机资源".into();
                        return Task::none();
                    }
                    let image = (w.disk_mode == WizardDiskMode::FromImage)
                        .then(|| w.image_file.trim().to_owned());
                    if image
                        .as_ref()
                        .is_some_and(|path| !Path::new(path).is_file())
                    {
                        self.status_banner = "请选择存在的 raw 镜像，或先完成下载与转换".into();
                        return Task::none();
                    }
                    if !w.iso_path.trim().is_empty() && !Path::new(w.iso_path.trim()).is_file() {
                        self.status_banner = "ISO 文件不存在".into();
                        return Task::none();
                    }

                    let mut bhyve = BhyveConfig::new_empty(&vm_id);
                    bhyve.set_global("cpus", cpus_num.to_string());
                    bhyve.set_global("cores", cpus_num.to_string());
                    bhyve.set_global("memory.size", format!("{mem_mb}M"));
                    bhyve.set_global("uuid", &vm_uuid);
                    let x86 = cfg!(target_arch = "x86_64");
                    let old_firmware = x86 && self.osrel < 1500023;
                    let bootvars = format!("{vm_dir}/uefi-vars.fd");
                    if old_firmware {
                        bhyve
                            .extra_raw
                            .insert("lpc.bootrom".into(), firmware_path().into());
                        if w.uefi_bootvars {
                            bhyve.extra_raw.insert("lpc.bootvars".into(), bootvars);
                        }
                    } else {
                        bhyve.set_global("bootrom", firmware_path());
                        if x86 && w.uefi_bootvars {
                            bhyve.set_global("bootvars", bootvars);
                        }
                    }
                    if x86 {
                        bhyve.set_global("x86.vmexit_on_hlt", "true");
                    }

                    if w.disk_mode != WizardDiskMode::NoDisk {
                        let Some(size_gb) = w
                            .disk_size_gb
                            .parse::<u64>()
                            .ok()
                            .filter(|&n| n > 0 && n <= i64::MAX as u64 / (1 << 30))
                        else {
                            self.status_banner = "请输入有效的磁盘容量（GiB）".into();
                            return Task::none();
                        };
                        let (backend_type, disk_path) = if image.is_some() {
                            (StorageBackendType::ImageFile, format!("{vm_dir}/disk0.img"))
                        } else if cfg.use_zfs && w.storage != StorageBackendType::ImageFile {
                            (w.storage, format!("/dev/zvol{vm_dir}/disk0"))
                        } else {
                            (StorageBackendType::ImageFile, format!("{vm_dir}/disk0.img"))
                        };
                        let slot = match w.disk_controller {
                            StorageController::AhciHd => 2,
                            StorageController::Nvme => 3,
                            StorageController::VirtioBlk => 5,
                            StorageController::VirtualScsi => 7,
                            StorageController::AhciCd => {
                                self.status_banner = "首盘请选择硬盘控制器".into();
                                return Task::none();
                            }
                        };
                        bhyve.devices.push(BhyveDevice::Storage(StorageDevice {
                            pci: PciSlot::new(0, slot, 0),
                            controller: w.disk_controller,
                            backend_type,
                            path: disk_path,
                            size_gb,
                            ..Default::default()
                        }));
                    }
                    let mac = self.next_mac();
                    let static_ipv4 =
                        image.is_some() && w.ci_mode == CloudInitMode::Minimal && w.ci_static_ipv4;
                    let cloud_init = match (image.is_some(), w.ci_mode) {
                        (true, CloudInitMode::Minimal) => {
                            Some(CloudInitSource::Minimal(CloudInitParams {
                                hostname: vm_id.clone(),
                                instance_id: vm_uuid.clone(),
                                username: w.ci_username.clone(),
                                ssh_pubkey: w.ci_ssh_key.clone(),
                                mac: mac.clone(),
                                use_sudo: w.ci_sudo,
                                use_doas: w.ci_doas,
                                static_ipv4: static_ipv4.then(|| {
                                    (w.ci_ipv4_cidr.clone(), w.ci_gw4.clone(), w.ci_dns4.clone())
                                }),
                                static_ipv6: None,
                            }))
                        }
                        (true, CloudInitMode::Files) => {
                            let path = Path::new(w.ci_dir.trim());
                            if !path.is_absolute()
                                || !["meta-data", "user-data", "network-config"]
                                    .iter()
                                    .all(|name| path.join(name).is_file())
                            {
                                self.status_banner =
                                    "请选择包含三个 Cloud-Init 文件的绝对路径".into();
                                return Task::none();
                            }
                            Some(CloudInitSource::Files(path.to_path_buf()))
                        }
                        _ => None,
                    };
                    let iso = if cloud_init.is_some() {
                        Some(format!("{vm_dir}/seed.iso"))
                    } else if !w.iso_path.trim().is_empty() {
                        Some(w.iso_path.trim().to_owned())
                    } else {
                        None
                    };
                    if let Some(path) = iso {
                        bhyve.devices.push(BhyveDevice::Storage(StorageDevice {
                            pci: PciSlot::new(0, 1, 0),
                            controller: StorageController::AhciCd,
                            path,
                            ro: true,
                            ..Default::default()
                        }));
                    }
                    bhyve.devices.push(BhyveDevice::Network(NetworkDevice {
                        pci: PciSlot::new(0, 10, 0),
                        model: NetworkModel::VirtioNet,
                        attachment: w.network_attachment.clone(),
                        backend: self.next_tap(),
                        mac,
                        mtu: 1500,
                    }));
                    if x86 && w.framebuffer {
                        let Some(tcp) = self.new_vnc_address(&vm_dir) else {
                            self.status_banner = "没有可用的 VNC 端口".into();
                            return Task::none();
                        };
                        bhyve.devices.push(BhyveDevice::Display(DisplayDevice {
                            pci: PciSlot::new(0, 29, 0),
                            tcp,
                            width: 1280,
                            height: 720,
                            vga: "off".into(),
                            wait_vnc: w.wait_vnc,
                            password: String::new(),
                        }));
                        bhyve.devices.push(BhyveDevice::UsbXhci(UsbDevice {
                            pci: PciSlot::new(0, 30, 0),
                            slot: 1,
                            slot_device: "tablet".into(),
                        }));
                    }

                    if x86 {
                        bhyve.devices.push(BhyveDevice::Lpc(LpcDevice {
                            pci: PciSlot::new(0, 31, 0),
                            bootrom: String::new(),
                            bootvars: String::new(),
                            com1: String::new(),
                            com2: String::new(),
                            com3: String::new(),
                            com4: String::new(),
                            fwcfg: String::new(),
                            pctestdev: false,
                        }));
                        bhyve
                            .extra_raw
                            .insert("lpc.com1.path".into(), format!("/dev/nmdm-{vm_id}.1A"));
                        bhyve.extra_raw.insert("lpc.fwcfg".into(), "bhyve".into());
                    }

                    let meta = VmMeta {
                        name: vm_id.clone(),
                        display_name,
                        description: w.description.clone(),
                        uuid: vm_uuid,
                        config_path: format!("{vm_dir}/bhyve_config.conf"),
                        system_type: w.system_type,
                        system_version: w.system_version.clone(),
                        image: if w.disk_mode == WizardDiskMode::FromImage {
                            "1".into()
                        } else {
                            "0".into()
                        },
                        ipaddress: static_ipv4
                            .then(|| w.ci_ipv4_cidr.split_once('/'))
                            .flatten()
                            .map(|(ip, _)| ip.to_owned())
                            .unwrap_or_default(),
                        ip6address: String::new(),
                        rdp: false,
                        ipv6: w.use_ipv6,
                        nat: false,
                        pf: false,
                    };

                    self.busy = true;
                    Task::perform(
                        async move {
                            let mut session = VmSession {
                                vm_id,
                                meta,
                                bhyve,
                                pf_rules: Default::default(),
                                dataset: None,
                                snapshots: Vec::new(),
                                state: VmState::Stopped,
                                pid: None,
                                load_error: None,
                            };
                            create_vm(
                                daemon_client(),
                                &cfg,
                                &mut session,
                                image.as_deref().map(Path::new),
                                cloud_init,
                            )
                            .await?;
                            if cfg.use_zfs {
                                session.dataset = vm_dataset(&cfg.vm_path, &session.vm_id);
                            }
                            Ok(session)
                        },
                        Message::WizardCreateDone,
                    )
                }
            },
            Message::WizardDownloadProgress(id, done, total)
                if self.download.as_ref().is_some_and(|(key, _)| *key == id) =>
            {
                self.wizard.progress = Some((done, total));
                Task::none()
            }
            Message::WizardDownloadDone(id, res)
                if self.download.as_ref().is_some_and(|(key, _)| *key == id) =>
            {
                self.download = None;
                self.wizard.downloading = false;
                self.wizard.progress = None;
                match res {
                    Ok(path) => {
                        self.wizard.image_file = path;
                        self.status_banner = "镜像下载并转换完成".into();
                    }
                    Err(e) => self.status_banner = format!("镜像处理失败: {e}"),
                }
                Task::none()
            }
            Message::WizardDownloadDone(..) | Message::WizardDownloadProgress(..) => Task::none(),
            Message::WizardCreateDone(res) => {
                self.busy = false;
                match res {
                    Ok(session) => {
                        self.active_modal = ActiveModal::None;
                        let disp = session.display_name();
                        self.selected_vm_id = Some(session.vm_id.clone());
                        self.vms.push(session);
                        self.vms
                            .sort_by(|a, b| a.display_name().cmp(&b.display_name()));
                        self.status_banner = format!("虚拟机 {disp} 创建成功");
                    }
                    Err(e) => self.status_banner = format!("创建失败: {e}"),
                }
                self.save_geometry_later()
            }
            Message::OpenSettingsModal => {
                if self.busy {
                    return Task::none();
                }
                self.settings_checks = SettingsChecks::scan(&self.config);
                self.settings_draft = Some(self.config.clone());
                self.active_modal = ActiveModal::Settings;
                Task::none()
            }
            Message::Settings(smsg) => {
                let Some(cfg) = self.settings_draft.as_mut() else {
                    return Task::none();
                };
                match smsg {
                    SettingsMsg::Section(sec) => {
                        self.settings_section = sec;
                        Task::none()
                    }
                    SettingsMsg::ImagesPath(s) => {
                        cfg.cloudvm_images_path = s;
                        Task::none()
                    }
                    SettingsMsg::VmPath(path) => {
                        cfg.vm_path = path;
                        Task::none()
                    }
                    SettingsMsg::BreezeCsd(enabled) => {
                        cfg.breeze_csd = enabled;
                        Task::none()
                    }
                    SettingsMsg::UseZfs(b) => {
                        cfg.use_zfs = b;
                        Task::none()
                    }
                    SettingsMsg::ZfsPool(s) => {
                        cfg.zfs_zpool = s;
                        Task::none()
                    }
                    SettingsMsg::ZfsOpts(s) => {
                        cfg.zfs_create_options = s;
                        Task::none()
                    }
                    SettingsMsg::UseDnsmasq(b) => {
                        cfg.use_dnsmasq = b;
                        Task::none()
                    }
                    SettingsMsg::UseIpv6(b) => {
                        cfg.use_ipv6 = b;
                        Task::none()
                    }
                    SettingsMsg::UsePf(b) => {
                        cfg.use_pf = b;
                        Task::none()
                    }
                    SettingsMsg::ThemePref(t) => {
                        cfg.theme_mode = t;
                        Task::none()
                    }
                    SettingsMsg::BridgeIf(s) => {
                        cfg.bridge_interface = s;
                        Task::none()
                    }
                    SettingsMsg::Subnet(s) => {
                        cfg.subnet = s;
                        Task::none()
                    }
                    SettingsMsg::Ipv6Prefix(s) => {
                        cfg.ipv6_prefix = s;
                        Task::none()
                    }
                    SettingsMsg::MakeIpv6Prefix => {
                        let guid = Uuid::new_v4();
                        let bytes = guid.as_bytes();
                        cfg.ipv6_prefix = format!(
                            "fd{:02x}:{:02x}{:02x}:{:02x}{:02x}:1::",
                            bytes[0], bytes[1], bytes[2], bytes[3], bytes[4]
                        );
                        Task::none()
                    }
                    SettingsMsg::ExtIf(s) => {
                        cfg.external_interface = s;
                        Task::none()
                    }
                    SettingsMsg::ExtIp4(s) => {
                        cfg.external_ipv4 = s;
                        Task::none()
                    }
                    SettingsMsg::RdpArgs(s) => {
                        cfg.xfreerdp_args = s;
                        Task::none()
                    }
                    SettingsMsg::Tool(tool, path) => {
                        self.settings_checks.tools[tool as usize] = executable(&path);
                        *match tool {
                            Tool::Bhyve => &mut cfg.bhyve_cmd,
                            Tool::Bhyvectl => &mut cfg.bhyvectl_cmd,
                            Tool::Bhyveload => &mut cfg.bhyveload_cmd,
                            Tool::QemuImg => &mut cfg.qemu_img_cmd,
                            Tool::Swtpm => &mut cfg.swtpm_cmd,
                            Tool::SwtpmIoctl => &mut cfg.swtpm_ioctl_cmd,
                            Tool::Vnc => &mut cfg.vncviewer_cmd,
                            Tool::Rdp => &mut cfg.xfreerdp_cmd,
                        } = path;
                        Task::none()
                    }
                    SettingsMsg::Save => {
                        if self.busy {
                            return Task::none();
                        }
                        let move_root = cfg.vm_path != self.config.vm_path;
                        if move_root && !self.drafts.is_empty() {
                            self.status_banner =
                                "更改 VM 根目录前，请先保存或丢弃未提交的虚拟机草稿".into();
                            return Task::none();
                        }
                        if move_root
                            && (!self.daemon_connected
                                || self.busy
                                || !self.vm_jobs.is_empty()
                                || self.vms.iter().any(|vm| vm.state.is_running()))
                        {
                            self.status_banner =
                                "更改 VM 根目录前，需要连接守护进程并关闭所有虚拟机".into();
                            return Task::none();
                        }
                        if !bhyvemgr_core::ipc::client::valid_zfs_options(&cfg.zfs_create_options) {
                            self.status_banner = "ZFS 创建参数只支持安全的 -o 属性=值 选项".into();
                            return Task::none();
                        }
                        let mut cfg = cfg.clone();
                        cfg.window_width = self.config.window_width;
                        cfg.window_height = self.config.window_height;
                        self.busy = true;
                        let old_root = self.config.vm_path.clone();
                        Task::perform(
                            async move {
                                tokio::task::spawn_blocking(move || {
                                    if move_root {
                                        cfg.save_common_path().map_err(|e| e.to_string())?;
                                    }
                                    if let Err(error) = cfg.save() {
                                        if move_root {
                                            let mut old = cfg.clone();
                                            old.vm_path = old_root;
                                            let _ = old.save_common_path();
                                        }
                                        return Err(error.to_string());
                                    }
                                    Ok(cfg)
                                })
                                .await
                                .map_err(|e| e.to_string())?
                            },
                            move |res| Message::SettingsSaved(move_root, res),
                        )
                    }
                }
            }
            Message::SettingsSaved(move_root, result) => {
                self.busy = false;
                match result {
                    Ok(mut cfg) => {
                        self.tools = ToolStatus::scan(&cfg);
                        (cfg.window_width, cfg.window_height) =
                            (self.config.window_width, self.config.window_height);
                        self.config = cfg;
                        self.settings_draft = None;
                        self.active_modal = ActiveModal::None;
                        if move_root {
                            self.restart_required = true;
                            self.daemon_connected = false;
                            self.status_banner = "VM 根目录已保存；请执行 service bhyvemgrd restart，然后重新打开本应用。".into();
                        } else {
                            self.status_banner = "已保存 gui.conf".into();
                        }
                    }
                    Err(error) => self.status_banner = format!("保存配置失败: {error}"),
                }
                self.save_geometry_later()
            }
            Message::OpenConfigPreview => {
                let Some(vm) = self.current_vm() else {
                    return Task::none();
                };
                let path = Path::new(&self.config.vm_path)
                    .join(&vm.vm_id)
                    .join("bhyve_config.conf");
                self.preview = "正在读取配置…".into();
                self.active_modal = ActiveModal::ConfigPreview;
                Task::perform(
                    async move {
                        tokio::fs::read_to_string(path)
                            .await
                            .map_err(|e| e.to_string())
                    },
                    Message::ConfigPreviewLoaded,
                )
            }
            Message::ConfigPreviewLoaded(res) => {
                self.preview = res.unwrap_or_else(|e| format!("读取失败：{e}"));
                Task::none()
            }
            Message::CloseModal => {
                if matches!(self.active_modal, ActiveModal::CreateWizard) && self.wizard.downloading
                {
                    self.status_banner = "镜像正在下载；如需关闭向导，请先点击「取消下载」".into();
                    return Task::none();
                }
                if self.busy
                    && matches!(
                        self.active_modal,
                        ActiveModal::CreateWizard | ActiveModal::Settings
                    )
                {
                    return Task::none();
                }
                self.active_modal = ActiveModal::None;
                self.settings_draft = None;
                self.rdp_state.password.clear();
                Task::none()
            }
        }
    }

    pub fn view(&self) -> Element<'_, Message> {
        let ready = self.daemon_connected && !self.busy && !self.restart_required;
        let new_vm = tool_button(
            Icon::Add,
            "新建虚拟机",
            ready && self.tools.firmware,
            Message::OpenCreateWizard,
            true,
        );
        let disabled_reason = if self.restart_required {
            Some("请先重启 bhyvemgrd 并重新打开应用")
        } else if !self.daemon_connected {
            Some("尚未连接 bhyvemgrd")
        } else if !self.tools.firmware {
            Some("未安装 bhyve 固件")
        } else if self.busy {
            Some("另一个全局操作正在执行")
        } else {
            None
        };
        let new_vm: Element<'_, Message> = if let Some(reason) = disabled_reason {
            iced::widget::tooltip(
                new_vm,
                text(reason).size(12),
                iced::widget::tooltip::Position::Bottom,
            )
            .style(theme::card)
            .into()
        } else {
            new_vm.into()
        };
        let top_bar = container(
            row![
                vm_actions(self),
                Space::new().width(Length::Fill),
                row![
                    new_vm,
                    tool_button(
                        Icon::Settings,
                        "设置",
                        !self.busy,
                        Message::OpenSettingsModal,
                        false
                    ),
                    tool_button(
                        Icon::Menu,
                        self.config.theme_mode.label_zh(),
                        !self.busy,
                        Message::CycleTheme,
                        false
                    )
                ]
                .spacing(6)
                .align_y(Alignment::Center)
            ]
            .spacing(6)
            .align_y(Alignment::Center),
        )
        .padding([5, 8])
        .width(Length::Fill)
        .style(theme::chrome);

        let right_workspace: Element<'_, Message> = if let Some(vm) = self.current_vm() {
            let active_tab = match self.active_tab {
                DetailTab::Snapshots if !self.config.use_zfs => DetailTab::Overview,
                DetailTab::Firewall if !self.config.use_pf => DetailTab::Overview,
                tab => tab,
            };
            let tab_btn = |tab: DetailTab, label: &'static str| {
                let mark = if active_tab == tab {
                    theme::tab_mark
                } else {
                    theme::chrome
                };
                column![
                    button(container(text(label).size(13)).center_y(27))
                        .height(35)
                        .padding([4, 12])
                        .style(theme::tab)
                        .on_press(Message::SwitchTab(tab)),
                    container(Space::new().width(Length::Fill).height(3)).style(mark),
                ]
                .width(Length::Shrink)
            };

            let tabs = container(
                row![
                    tab_btn(DetailTab::Overview, "概览"),
                    tab_btn(DetailTab::Compute, "计算与固件"),
                    tab_btn(DetailTab::Devices, "设备与存储"),
                    self.config
                        .use_zfs
                        .then(|| tab_btn(DetailTab::Snapshots, "ZFS 快照")),
                    self.config
                        .use_pf
                        .then(|| tab_btn(DetailTab::Firewall, "PF 防火墙")),
                ]
                .spacing(4)
                .wrap(),
            )
            .width(Length::Fill)
            .padding([0, 4])
            .style(theme::chrome);

            let vm_ready = self.can_command(vm);
            let read_only = !self.can_edit(vm);
            let draft = self.drafts.get(&vm.vm_id);
            let body = if let Some(error) = &vm.load_error {
                scrollable(
                    container(
                        text(error)
                            .size(13)
                            .wrapping(iced::widget::text::Wrapping::WordOrGlyph),
                    )
                    .padding(20),
                )
                .height(Length::Fill)
                .into()
            } else {
                match active_tab {
                    DetailTab::Overview => {
                        view_overview(vm, read_only, &self.config.bridge_interface)
                    }
                    DetailTab::Compute if read_only => self.read_only_config(vm, false),
                    DetailTab::Devices if read_only => self.read_only_config(vm, true),
                    DetailTab::Compute => view_compute(
                        vm,
                        self.show_compute_advanced,
                        self.osrel >= 1403000,
                        self.tools.tpm,
                        cfg!(target_arch = "x86_64") && self.osrel < 1500023,
                    ),
                    DetailTab::Devices => view_devices(
                        vm,
                        self.selected_device_idx,
                        draft.map(|draft| &draft.inputs),
                        self.can_create_disk,
                        &self.config.bridge_interface,
                        &self.bridges,
                    ),
                    DetailTab::Snapshots => view_snapshots(vm, &self.snapshot_suffix, vm_ready),
                    DetailTab::Firewall => {
                        view_firewall(vm, &self.config, &self.pf_editor, self.can_edit_pf(vm))
                    }
                }
            };

            column![
                tabs,
                (active_tab == DetailTab::Overview || vm.load_error.is_some())
                    .then(|| view_header(vm, vm_ready)),
                draft
                    .is_some()
                    .then(|| container(text("有未保存的修改").size(12)).padding([3, 20])),
                body
            ]
            .width(Length::Fill)
            .height(Length::Fill)
            .into()
        } else {
            container(
                column![
                    text("暂无虚拟机").size(18),
                    text("点击右上角「+ 新建虚拟机」创建第一台大写名称（如 UPSTAR）的 bhyve 实例")
                        .size(13),
                ]
                .spacing(8)
                .align_x(Alignment::Center),
            )
            .width(Length::Fill)
            .height(Length::Fill)
            .center_x(Length::Fill)
            .center_y(Length::Fill)
            .into()
        };

        let separator =
            || container(Space::new().width(Length::Fill).height(1)).style(theme::divider);
        let main_split = row![
            view_sidebar(self),
            container(Space::new().width(1).height(Length::Fill)).style(theme::divider),
            right_workspace
        ]
        .height(Length::Fill);

        let connection = if self.restart_required {
            "需重启服务"
        } else if self.daemon_connected {
            "bhyvemgrd 在线"
        } else if self.connecting {
            "连接或对账中"
        } else {
            "bhyvemgrd 离线"
        };
        let count = self
            .vms
            .iter()
            .filter(|vm| vm.state == VmState::Running)
            .count();
        let (cpus, memory) = self
            .vms
            .iter()
            .filter(|vm| vm.state == VmState::Running)
            .fold((0u64, 0u64), |(cpu, mem), vm| {
                (
                    cpu.saturating_add(vm.bhyve.get_global("cpus").parse().unwrap_or(1)),
                    mem.saturating_add(
                        memory_bytes(&vm.bhyve.get_global("memory.size")).unwrap_or(0),
                    ),
                )
            });
        let status_bar = container(
            column![
                row![
                    text(connection).size(12),
                    text(format!(
                        "运行 {count} 台 · vCPU {cpus} · {:.1} GiB",
                        memory as f64 / (1u64 << 30) as f64
                    ))
                    .size(12),
                    text(&self.host_label)
                        .size(12)
                        .width(Length::Fill)
                        .wrapping(iced::widget::text::Wrapping::WordOrGlyph),
                ]
                .spacing(10)
                .align_y(Alignment::Center),
                (matches!(self.active_modal, ActiveModal::None) && !self.status_banner.is_empty())
                    .then(|| {
                        container(
                            scrollable(
                                container(
                                    text(&self.status_banner)
                                        .size(12)
                                        .width(Length::Fill)
                                        .wrapping(iced::widget::text::Wrapping::WordOrGlyph),
                                )
                                .padding(iced::Padding {
                                    right: 12.0,
                                    ..Default::default()
                                }),
                            )
                            .height(Length::Shrink),
                        )
                        .max_height(36.0)
                    }),
            ]
            .spacing(3),
        )
        .padding([3, 8])
        .width(Length::Fill)
        .style(theme::chrome);

        let base: Element<'_, Message> = column![
            top_bar,
            (!self.cjk_available).then(|| container(
                text("Install noto-sans-sc for Chinese text.").size(12)
            )
            .padding([4, 8])
            .width(Length::Fill)
            .style(theme::chrome)),
            separator(),
            main_split,
            separator(),
            status_bar
        ]
        .height(Length::Fill)
        .into();

        let modal_content: Option<Element<'_, Message>> = match &self.active_modal {
            ActiveModal::None => None,
            ActiveModal::AddDevice => self.current_vm().map(view_add_device_modal),
            ActiveModal::CreateWizard => Some(view_create_wizard(
                &self.wizard,
                &self.config,
                self.tools.qemu,
                self.busy,
                &self.bridges,
            )),
            ActiveModal::Settings => self.settings_draft.as_ref().map(|cfg| {
                view_settings_modal(
                    cfg,
                    self.settings_section,
                    self.system_theme,
                    self.osrel,
                    &self.settings_checks,
                )
            }),
            ActiveModal::Rdp => self.current_vm().map(|vm| {
                view_rdp_modal(
                    &vm.display_name(),
                    bhyvemgr_core::sys::viewers::rdp_host(vm),
                    &self.rdp_state,
                )
            }),
            ActiveModal::Rename(raw) => Some(
                container(
                    column![
                        text("重命名虚拟机 (自动保持大写显示)").size(16),
                        text_input("UPSTAR", raw)
                            .on_input(Message::RenameInputChanged)
                            .padding(7),
                        row![
                            Space::new().width(Length::Fill),
                            button(text("取消").size(12))
                                .padding([6, 12])
                                .style(theme::tool)
                                .on_press(Message::CloseModal),
                            button(text("确认重命名").size(12))
                                .padding([6, 14])
                                .style(theme::primary_tool)
                                .on_press(Message::ConfirmRename),
                        ]
                        .spacing(8),
                    ]
                    .spacing(12),
                )
                .padding(20)
                .width(Length::Fixed(420.0))
                .style(theme::dialog)
                .into(),
            ),
            ActiveModal::DeleteConfirm(force) => self.current_vm().map(|vm| {
                self.typed_confirmation(
                    vm,
                    if *force {
                        "强制删除"
                    } else {
                        "永久删除"
                    },
                    if *force {
                        "常规删除失败。强制模式可以卸载占用的 ZFS 数据集，数据仍无法恢复。"
                    } else {
                        "将永久删除虚拟机的磁盘、配置和快照。"
                    },
                    Message::ConfirmDelete,
                )
            }),
            ActiveModal::ForceConfirm(id) => {
                self.current_vm().filter(|vm| &vm.vm_id == id).map(|vm| {
                    self.confirm_dialog(
                        format!("强制关机 {}？", vm.display_name()),
                        "将立即停止来宾系统，未保存的数据可能丢失，文件系统也可能受损。虚拟机磁盘、配置和快照会保留。",
                        "强制关机",
                        Message::StopVm(true),
                    )
                })
            }
            ActiveModal::DiscardChanges(..) => Some(self.confirm_dialog(
                "有未保存的更改".into(),
                "继续将丢弃当前虚拟机中所有未保存的修改。",
                "丢弃更改",
                Message::DiscardEdits,
            )),
            ActiveModal::SnapshotConfirm(name, rollback) => Some(self.confirm_dialog(
                format!("{}快照 {name}？", if *rollback { "回滚到" } else { "删除" }),
                if *rollback && self.current_vm().is_some_and(VmSession::uses_zvol) {
                    "会删除更新的快照；子 ZVOL 不回滚，磁盘内容保持现状。"
                } else if *rollback {
                    "回滚会丢弃该快照之后的数据和更新的快照。"
                } else {
                    "删除后无法恢复此快照。"
                },
                if *rollback {
                    "确认回滚"
                } else {
                    "确认删除"
                },
                Message::ConfirmSnapshot,
            )),
            ActiveModal::ConfigPreview => self.current_vm().map(|vm| {
                let raw_conf = self.preview.clone();
                container(
                    column![
                        text(format!("bhyve_config.conf · {}", vm.display_name()))
                            .size(15)
                            .width(Length::Fill)
                            .wrapping(iced::widget::text::Wrapping::WordOrGlyph),
                        row![
                            Space::new().width(Length::Fill),
                            button(text("复制原文").size(12))
                                .padding([4, 10])
                                .style(theme::tool)
                                .on_press(Message::CopyText(
                                    "bhyve_config.conf".into(),
                                    raw_conf.clone()
                                )),
                            button(text("关闭").size(12))
                                .padding([4, 10])
                                .style(theme::tool)
                                .on_press(Message::CloseModal),
                        ]
                        .align_y(Alignment::Center),
                        horizontal_rule(1),
                        scrollable(text(raw_conf).font(Font::MONOSPACE).size(12))
                            .height(Length::Fixed(400.0)),
                    ]
                    .spacing(10),
                )
                .padding(18)
                .width(Length::Fixed(640.0))
                .style(theme::dialog)
                .into()
            }),
        };

        let body = if let Some(modal) = modal_content {
            let modal_width = match self.active_modal {
                ActiveModal::Settings => 720.0,
                ActiveModal::AddDevice | ActiveModal::CreateWizard | ActiveModal::ConfigPreview => {
                    640.0
                }
                ActiveModal::Rename(_) | ActiveModal::Rdp => 420.0,
                _ => 460.0,
            };
            let modal = column![
                modal,
                self.modal_notice.as_ref().map(|notice| {
                    container(
                        text(notice)
                            .size(12)
                            .width(Length::Fill)
                            .wrapping(iced::widget::text::Wrapping::WordOrGlyph),
                    )
                    .width(Length::Fixed(modal_width))
                    .padding(10)
                    .style(theme::chrome)
                }),
            ]
            .align_x(Alignment::Center);
            let backdrop = container(scrollable(modal).height(Length::Shrink))
                .padding(12)
                .width(Length::Fill)
                .height(Length::Fill)
                .center_x(Length::Fill)
                .center_y(Length::Fill)
                .style(|_| container::Style {
                    background: Some(Color::from_rgba(0.0, 0.0, 0.0, 0.55).into()),
                    ..Default::default()
                });
            stack([base, iced::widget::opaque(backdrop)]).into()
        } else {
            base
        };
        if self.draw_csd { self.csd(body) } else { body }
    }

    fn confirm_dialog(
        &self,
        title: String,
        detail: &'static str,
        action: &'static str,
        message: Message,
    ) -> Element<'_, Message> {
        container(
            column![
                text(title)
                    .size(16)
                    .width(Length::Fill)
                    .wrapping(iced::widget::text::Wrapping::WordOrGlyph),
                text(detail).size(13),
                row![
                    Space::new().width(Length::Fill),
                    button("取消")
                        .style(theme::tool)
                        .on_press(Message::CloseModal),
                    button(action).style(theme::danger).on_press_maybe(
                        (!matches!(&message, Message::StopVm(true))
                            || self.current_vm().is_some_and(|vm| self.can_force(vm)))
                        .then_some(message)
                    ),
                ]
                .spacing(8),
            ]
            .spacing(12),
        )
        .width(Length::Fixed(460.0))
        .padding(18)
        .style(theme::dialog)
        .into()
    }

    fn typed_confirmation(
        &self,
        vm: &VmSession,
        action: &'static str,
        detail: &'static str,
        command: Message,
    ) -> Element<'_, Message> {
        let name = vm.display_name();
        container(
            column![
                text(format!("{action} {name}？"))
                    .size(16)
                    .width(Length::Fill)
                    .wrapping(iced::widget::text::Wrapping::WordOrGlyph),
                text(detail).size(13),
                text(format!("请输入 {name} 确认"))
                    .size(12)
                    .width(Length::Fill)
                    .wrapping(iced::widget::text::Wrapping::WordOrGlyph),
                text_input(&name, &self.confirmed_name)
                    .on_input(Message::ConfirmText)
                    .padding(7),
                row![
                    Space::new().width(Length::Fill),
                    button("取消")
                        .on_press(Message::CloseModal)
                        .style(theme::tool),
                    button(action).style(theme::danger).on_press_maybe(
                        (self.can_command(vm) && self.confirmed_name == name).then_some(command)
                    ),
                ]
                .spacing(8),
            ]
            .spacing(12),
        )
        .padding(16)
        .width(460)
        .style(theme::dialog)
        .into()
    }

    fn read_only_config(&self, vm: &VmSession, devices: bool) -> Element<'_, Message> {
        let text_value = if devices {
            vm.bhyve
                .devices
                .iter()
                .map(|device| {
                    format!(
                        "{:<10}  {:<16}  {}",
                        device.pci(),
                        device.device_name(),
                        device.summary()
                    )
                })
                .collect::<Vec<_>>()
                .join("\n")
        } else {
            vm.bhyve
                .globals
                .iter()
                .map(|(key, value)| format!("{key:<24} {value}"))
                .collect::<Vec<_>>()
                .join("\n")
        };
        scrollable(
            column![
                text("配置当前只读").size(13),
                text(text_value)
                    .font(Font::MONOSPACE)
                    .size(12)
                    .width(Length::Fill)
                    .wrapping(iced::widget::text::Wrapping::WordOrGlyph)
            ]
            .spacing(12)
            .padding(theme::PAGE_PADDING),
        )
        .height(Length::Fill)
        .into()
    }

    fn csd<'a>(&'a self, body: Element<'a, Message>) -> Element<'a, Message> {
        use iced::widget::mouse_area;
        let edge = |w: Length, h: Length, dir| {
            use mouse::Interaction;
            use window::Direction;
            let cursor = match dir {
                Direction::North | Direction::South => Interaction::ResizingVertically,
                Direction::East | Direction::West => Interaction::ResizingHorizontally,
                Direction::NorthEast | Direction::SouthWest => Interaction::ResizingDiagonallyUp,
                Direction::NorthWest | Direction::SouthEast => Interaction::ResizingDiagonallyDown,
            };
            mouse_area(Space::new().width(w).height(h))
                .interaction(cursor)
                .on_press(Message::WindowAction(WindowAction::Resize(dir)))
        };
        let title = container(
            row![
                mouse_area(
                    container(text("BhyveMgr · FreeBSD").size(13))
                        .center_x(Length::Fill)
                        .center_y(30)
                )
                .on_press(Message::WindowAction(WindowAction::Drag))
                .on_double_click(Message::WindowAction(WindowAction::Maximize)),
                button("−")
                    .style(theme::tool)
                    .on_press(Message::WindowAction(WindowAction::Minimize)),
                button(if self.maximized { "❐" } else { "□" })
                    .style(theme::tool)
                    .on_press(Message::WindowAction(WindowAction::Maximize)),
                button("×")
                    .style(theme::tool)
                    .on_press(Message::WindowAction(WindowAction::Close)),
            ]
            .align_y(Alignment::Center)
            .spacing(3),
        )
        .height(30)
        .style(theme::titlebar);
        let content = column![title, body]
            .width(Length::Fill)
            .height(Length::Fill);
        if self.maximized {
            return container(content).style(theme::titlebar).into();
        }
        container(column![
            row![
                edge(6.into(), 6.into(), window::Direction::NorthWest),
                edge(Length::Fill, 6.into(), window::Direction::North),
                edge(6.into(), 6.into(), window::Direction::NorthEast)
            ],
            row![
                edge(6.into(), Length::Fill, window::Direction::West),
                content,
                edge(6.into(), Length::Fill, window::Direction::East)
            ]
            .height(Length::Fill),
            row![
                edge(6.into(), 6.into(), window::Direction::SouthWest),
                edge(Length::Fill, 6.into(), window::Direction::South),
                edge(6.into(), 6.into(), window::Direction::SouthEast)
            ],
        ])
        .style(theme::titlebar)
        .into()
    }
}

fn memory_bytes(input: &str) -> Option<u64> {
    let amount = input.as_bytes().last()?.to_ascii_uppercase();
    let unit = match amount {
        b'M' => 1 << 20,
        b'G' => 1 << 30,
        _ => return None,
    };
    input
        .get(..input.len() - 1)?
        .parse::<u64>()
        .ok()?
        .checked_mul(unit)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vm(id: &str, state: VmState) -> VmSession {
        let mut vm = VmSession::orphan(id.into());
        vm.load_error = None;
        vm.state = state;
        vm
    }

    fn connected_app(first: VmSession, second: Option<VmSession>) -> App {
        let (mut app, _) = App::new(AppConfig::default(), true);
        app.selected_vm_id = Some(first.vm_id.clone());
        app.vms = std::iter::once(first).chain(second).collect();
        app.daemon_connected = true;
        app.connecting = false;
        app
    }

    #[test]
    fn shutting_down_one_vm_does_not_block_the_other() {
        let mut app = connected_app(
            vm("first", VmState::Running),
            Some(vm("second", VmState::Stopped)),
        );
        let graceful = app.update(Message::StopVm(false));
        assert!(!app.busy);
        assert_eq!(app.current_vm().unwrap().state, VmState::Stopping);
        assert!(app.can_force(app.current_vm().unwrap()));
        let _ = app.update(Message::SelectVm("second".into()));
        let _ = app.update(Message::SwitchTab(DetailTab::Compute));
        assert_eq!(app.active_tab, DetailTab::Compute);
        assert_eq!(app.current_vm().unwrap().vm_id, "second");
        assert!(app.can_edit(app.current_vm().unwrap()));
        let _ = app.update(Message::ReloadVms);
        assert_eq!(app.load_epoch, 2);
        let _ = app.update(Message::SelectVm("first".into()));
        let _ = app.update(Message::OpenForceConfirm);
        let _ = app.update(Message::StopVm(true));
        assert!(matches!(app.vm_jobs.get("first"), Some(VmJob::Stop(None))));
        assert!(!app.can_force(app.current_vm().unwrap()));
        drop(graceful);
    }

    #[test]
    fn force_shutdown_requires_confirmation_for_the_selected_vm() {
        let mut app = connected_app(
            vm("first", VmState::Running),
            Some(vm("second", VmState::Stopped)),
        );
        assert!(app.can_force(app.current_vm().unwrap()));
        let _ = app.update(Message::StopVm(true));
        assert!(app.vm_jobs.is_empty());
        let _ = app.update(Message::OpenForceConfirm);
        assert!(matches!(&app.active_modal, ActiveModal::ForceConfirm(id) if id == "first"));
        let _ = app.update(Message::CloseModal);
        let _ = app.update(Message::StopVm(true));
        assert!(app.vm_jobs.is_empty());
        let _ = app.update(Message::OpenForceConfirm);
        let _ = app.update(Message::SelectVm("second".into()));
        let _ = app.update(Message::StopVm(true));
        assert!(app.vm_jobs.is_empty());
        assert!(matches!(app.active_modal, ActiveModal::None));
        let _ = app.update(Message::SelectVm("first".into()));
        let _ = app.update(Message::OpenForceConfirm);
        let _ = app.update(Message::StopVm(true));
        assert!(matches!(app.vm_jobs.get("first"), Some(VmJob::Stop(None))));
        assert_eq!(app.current_vm().unwrap().state, VmState::Stopping);
        assert!(!app.can_force(app.current_vm().unwrap()));
        let _ = app.update(Message::SelectVm("second".into()));
        assert!(!app.can_force(app.current_vm().unwrap()));
    }

    #[test]
    fn force_shutdown_is_available_while_gracefully_stopping_without_local_job() {
        let mut app = connected_app(vm("first", VmState::Stopping), None);
        assert!(app.can_force(app.current_vm().unwrap()));
        app.daemon_connected = false;
        assert!(!app.can_force(app.current_vm().unwrap()));
        app.daemon_connected = true;
        app.restart_required = true;
        assert!(!app.can_force(app.current_vm().unwrap()));
    }

    #[test]
    fn delayed_exit_event_keeps_confirmed_shutdown_stopped() {
        let mut app = connected_app(vm("first", VmState::Running), None);
        let _ = app.update(Message::OpenForceConfirm);
        let _ = app.update(Message::StopVm(true));
        let _ = app.update(Message::Daemon(DaemonEvent::VmStateChanged {
            vmname: "first".into(),
            state: "vmException".into(),
        }));
        assert_eq!(app.current_vm().unwrap().state, VmState::Stopping);
        let _ = app.update(Message::StopVmDone("first".into(), Ok(())));
        for state in ["vmException", "vmRebooted"] {
            let _ = app.update(Message::Daemon(DaemonEvent::VmStateChanged {
                vmname: "first".into(),
                state: state.into(),
            }));
            assert_eq!(app.current_vm().unwrap().state, VmState::Stopped);
            assert!(app.vm_jobs.is_empty());
        }
    }

    #[test]
    fn saving_hardware_and_refreshing_preserve_other_drafts() {
        let mut app = connected_app(
            vm("first", VmState::Stopped),
            Some(vm("second", VmState::Stopped)),
        );
        app.config.use_pf = true;
        let _ = app.update(Message::MetaDescriptionChanged("备注草稿".into()));
        let _ = app.update(Message::MetaNatToggled(true));
        let _ = app.update(Message::SwitchTab(DetailTab::Compute));
        let _ = app.update(Message::GlobalChanged("memory.size".into(), "4G".into()));
        let _ = app.update(Message::SwitchTab(DetailTab::Devices));
        assert!(matches!(app.active_modal, ActiveModal::None));
        let hardware = app.current_vm().unwrap().bhyve.clone();
        app.begin_vm_write("first");
        let _ = app.update(Message::SelectVm("second".into()));
        assert_eq!(app.current_vm().unwrap().vm_id, "second");
        let _ = app.update(Message::HardwareSaved("first".into(), Ok(hardware.clone())));
        let mut fresh = vm("first", VmState::Stopped);
        fresh.bhyve = hardware;
        fresh.meta.description = "磁盘备注".into();
        app.refresh_vms(vec![fresh, vm("second", VmState::Stopped)]);
        let _ = app.update(Message::SelectVm("first".into()));
        let first = app.current_vm().unwrap();
        assert_eq!(first.meta.description, "备注草稿");
        assert!(first.meta.nat);
        let _ = app.update(Message::SelectVm("second".into()));
        assert!(matches!(app.active_modal, ActiveModal::DiscardChanges(..)));
        let _ = app.update(Message::DiscardEdits);
        let first = app.vms.iter().find(|vm| vm.vm_id == "first").unwrap();
        assert_eq!(first.meta.description, "磁盘备注");
        assert!(!first.meta.nat);
        assert_eq!(first.bhyve.get_global("memory.size"), "4G");
    }

    #[test]
    fn network_attachment_edit_is_drafted_and_does_not_change_tap() {
        let mut first = vm("first", VmState::Stopped);
        first
            .bhyve
            .devices
            .push(BhyveDevice::Network(NetworkDevice {
                pci: PciSlot::new(0, 10, 0),
                model: NetworkModel::VirtioNet,
                backend: "tap1".into(),
                mac: String::new(),
                mtu: 1500,
                attachment: NetworkAttachment::Auto,
            }));
        let idx = first.bhyve.devices.len() - 1;
        let mut app = connected_app(first, None);
        app.bridges = vec!["bhyve0".into(), "bridge1".into()];
        let _ = app.update(Message::EditDevice(
            idx,
            DeviceFieldMsg::NetworkAttachment(NetworkAttachment::Bridged("bridge1".into())),
        ));
        let BhyveDevice::Network(nic) = &app.current_vm().unwrap().bhyve.devices[idx] else {
            panic!("expected NIC")
        };
        assert_eq!(nic.attachment, NetworkAttachment::Bridged("bridge1".into()));
        assert_eq!(nic.backend, "tap1");
        assert!(app.drafts.contains_key("first"));
        app.current_vm_mut().unwrap().state = VmState::Running;
        let _ = app.update(Message::EditDevice(
            idx,
            DeviceFieldMsg::NetworkAttachment(NetworkAttachment::Isolated),
        ));
        let BhyveDevice::Network(nic) = &app.current_vm().unwrap().bhyve.devices[idx] else {
            panic!("expected NIC")
        };
        assert_eq!(nic.attachment, NetworkAttachment::Bridged("bridge1".into()));
    }

    #[test]
    fn wizard_network_attachment_changes_without_altering_other_fields() {
        let mut app = connected_app(vm("first", VmState::Stopped), None);
        app.active_modal = ActiveModal::CreateWizard;
        assert_eq!(app.wizard.network_attachment, NetworkAttachment::Auto);
        let _ = app.update(Message::Wizard(WizardMsg::NetworkAttachment(
            NetworkAttachment::Isolated,
        )));
        assert_eq!(app.wizard.network_attachment, NetworkAttachment::Isolated);
        assert_eq!(app.wizard.cpus, CreateWizardState::default().cpus);
    }

    #[test]
    fn typed_inputs_remain_editable_and_validate_on_save() {
        let mut first = vm("first", VmState::Stopped);
        first
            .bhyve
            .devices
            .push(BhyveDevice::Network(NetworkDevice {
                pci: PciSlot::new(0, 10, 0),
                model: NetworkModel::VirtioNet,
                attachment: NetworkAttachment::Auto,
                backend: "tap1".into(),
                mac: String::new(),
                mtu: 1500,
            }));
        let nic = first.bhyve.devices.len() - 1;
        let mut app = connected_app(first, None);
        let _ = app.update(Message::EditDevice(
            nic,
            DeviceFieldMsg::Text("mtu", String::new()),
        ));
        let _ = app.update(Message::EditDevice(
            nic,
            DeviceFieldMsg::PciSlot("0..0".into()),
        ));
        assert_eq!(app.drafts["first"].inputs.get(nic, "PCI"), Some("0..0"));
        assert_eq!(app.drafts["first"].inputs.get(nic, "mtu"), Some(""));
        let _ = app.update(Message::SaveBhyveConfig);
        assert!(app.status_banner.contains("格式无效"));
        assert_eq!(
            *app.current_vm().unwrap().bhyve.devices[nic].pci(),
            PciSlot::new(0, 10, 0)
        );
        let _ = app.update(Message::EditDevice(
            nic,
            DeviceFieldMsg::PciSlot("0.11.0".into()),
        ));
        let _ = app.update(Message::EditDevice(
            nic,
            DeviceFieldMsg::Text("mtu", "9000".into()),
        ));
        let mut config = app.current_vm().unwrap().bhyve.clone();
        app.drafts["first"].inputs.apply(&mut config).unwrap();
        assert!(
            matches!(&config.devices[nic], BhyveDevice::Network(device) if device.mtu == 9000 && device.pci == PciSlot::new(0, 11, 0))
        );
    }

    #[test]
    fn close_modal_does_not_cancel_a_download_and_password_is_not_filtered() {
        let mut app = connected_app(vm("first", VmState::Stopped), None);
        app.active_modal = ActiveModal::CreateWizard;
        app.wizard.image_url = "https://example.invalid/image.raw".into();
        let download = app.update(Message::Wizard(WizardMsg::DownloadImage));
        let _ = app.update(Message::CloseModal);
        assert!(matches!(app.active_modal, ActiveModal::CreateWizard));
        assert!(app.wizard.downloading && app.download.is_some());
        let _ = app.update(Message::Wizard(WizardMsg::CancelDownload));
        let _ = app.update(Message::CloseModal);
        assert!(matches!(app.active_modal, ActiveModal::None));
        drop(download);
        let _ = app.update(Message::RdpPassChanged("测试·påss".into()));
        assert_eq!(app.rdp_state.password, "测试·påss");
    }

    #[test]
    fn tpm_disable_works_without_swtpm_and_clears_its_properties() {
        let mut first = vm("first", VmState::Stopped);
        first.bhyve.set_global("tpm.type", "swtpm");
        first
            .bhyve
            .set_global("tpm.path", "/invalid/old-swtpm.sock");
        first.bhyve.set_global("tpm.version", "2.0");
        let mut app = connected_app(first, None);
        app.tools.tpm = false;
        let _ = app.update(Message::GlobalChanged("tpm.type".into(), String::new()));
        let config = &app.current_vm().unwrap().bhyve;
        for key in ["tpm.type", "tpm.path", "tpm.version"] {
            assert!(config.get_global(key).is_empty());
        }
    }
}

#[cfg(test)]
#[path = "layout_test.rs"]
mod layout_test;

#[cfg(all(test, target_os = "freebsd"))]
#[path = "live_actions.rs"]
mod live_actions;
