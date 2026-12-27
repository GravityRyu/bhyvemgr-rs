use std::collections::{HashSet, VecDeque};
use std::sync::Arc;
use std::time::Duration;

use futures::{SinkExt, StreamExt};
use serde::Serialize;
use serde_json::Value;
use thiserror::Error;
use tokio::net::UnixStream;
use tokio::sync::{Mutex, broadcast, mpsc, oneshot};
use tokio::time::Instant;
use tokio_util::codec::{FramedRead, FramedWrite, LinesCodec};
use uuid::Uuid;

use super::protocol::{DaemonMessage, DaemonVmEntry, Envelope, parse_daemon_line};
use crate::config::app_conf::BHYVEMGRD_SOCKET;
use crate::model::vm::{daemon_safe_id, valid_disk_id};

#[derive(Debug, Error)]
pub enum IpcError {
    #[error("{0}")]
    Connect(String),
    #[error("未连接到 bhyvemgrd")]
    NotConnected,
    #[error("{0} 超时")]
    Timeout(&'static str),
    #[error("协议失步：{0}")]
    Protocol(String),
    #[error("守护进程不支持 {0}")]
    Unsupported(&'static str),
    #[error("守护进程执行 {0} 失败，详见 /var/log/bhyvemgrd.log")]
    Daemon(&'static str),
    #[error("不支持的参数：{0}")]
    Invalid(&'static str),
}

#[derive(Debug, Clone)]
pub enum DaemonEvent {
    Connected,
    Disconnected(String),
    Snapshot(Vec<DaemonVmEntry>),
    VmStateChanged { vmname: String, state: String },
}

struct Request {
    id: String,
    method: &'static str,
    vm: Option<String>,
    wire: String,
    timeout: Duration,
    reply: oneshot::Sender<Result<Value, IpcError>>,
}

struct Pending {
    id: String,
    vm: Option<String>,
    method: &'static str,
    deadline: Instant,
    reply: Option<oneshot::Sender<Result<Value, IpcError>>>,
}

#[derive(Clone)]
pub struct BhyvemgrdClient {
    tx: Arc<Mutex<Option<mpsc::Sender<Request>>>>,
    registered: Arc<Mutex<HashSet<String>>>,
    events: broadcast::Sender<DaemonEvent>,
}

impl Default for BhyvemgrdClient {
    fn default() -> Self {
        Self::new()
    }
}

// A method defines its own serializable fields. No caller can supply arbitrary JSON
// or omit the object that the server expects as `params`.
macro_rules! task {
    ($client:expr, $method:literal, $ms:literal, $key:expr, { $($name:ident : $type:ty = $value:expr),+ $(,)? }) => {{
        #[derive(Serialize)]
        struct Params<'a> { $($name: $type,)+ }
        $client.request($method, &Params { $($name: $value,)+ }, $ms, $key).await
    }};
}

impl BhyvemgrdClient {
    pub fn new() -> Self {
        let (events, _) = broadcast::channel(128);
        Self {
            tx: Arc::new(Mutex::new(None)),
            registered: Arc::new(Mutex::new(HashSet::new())),
            events,
        }
    }

    pub fn subscribe(&self) -> broadcast::Receiver<DaemonEvent> {
        self.events.subscribe()
    }

    pub async fn connect(&self, socket_path: Option<&str>) -> Result<(), IpcError> {
        let mut tx = self.tx.lock().await;
        if tx.is_some() {
            return Ok(());
        }
        let path = socket_path.unwrap_or(BHYVEMGRD_SOCKET);
        let stream = UnixStream::connect(path).await.map_err(|error| {
            let hint = match error.kind() {
                std::io::ErrorKind::NotFound => "套接字不存在，请检查 service bhyvemgrd start",
                std::io::ErrorKind::PermissionDenied => {
                    "无法访问套接字，请检查 bhyvemgrd 用户组及登录会话"
                }
                std::io::ErrorKind::ConnectionRefused => "连接被拒绝，守护进程可能已退出",
                _ => "无法连接守护进程",
            };
            IpcError::Connect(format!("{hint}（{path}: {error}）"))
        })?;
        let (read, write) = stream.into_split();
        let mut reader = FramedRead::new(read, LinesCodec::new_with_max_length(1024 * 1024));
        let mut writer = FramedWrite::new(write, LinesCodec::new());
        let first = tokio::time::timeout(Duration::from_secs(3), reader.next())
            .await
            .map_err(|_| IpcError::Connect("等待快照超时；可能已有另一个客户端连接".into()))?;
        let DaemonMessage::Snapshot(snapshot) = decode(first)? else {
            return Err(IpcError::Protocol("首条消息不是快照".into()));
        };
        *self.registered.lock().await = snapshot.iter().map(|entry| entry.vmname.clone()).collect();
        let (sender, mut requests) = mpsc::channel::<Request>(64);
        *tx = Some(sender);
        let _ = self.events.send(DaemonEvent::Snapshot(snapshot));
        let connection = Arc::downgrade(&self.tx);
        let events = self.events.clone();
        let registered = Arc::clone(&self.registered);
        tokio::spawn(async move {
            let mut pending = VecDeque::<Pending>::new();
            let error = loop {
                let now = Instant::now();
                let deadline = pending
                    .iter()
                    .map(|item| item.deadline)
                    .min()
                    .unwrap_or(now + Duration::from_secs(3600));
                tokio::select! {
                    line = reader.next() => match decode(line) {
                        Ok(DaemonMessage::VmStateChanged { vmname, state }) => {
                            let _ = events.send(DaemonEvent::VmStateChanged { vmname, state });
                        }
                        Ok(DaemonMessage::Snapshot(snapshot)) => {
                            *registered.lock().await = snapshot.iter().map(|entry| entry.vmname.clone()).collect();
                            let _ = events.send(DaemonEvent::Snapshot(snapshot));
                        }
                        Ok(DaemonMessage::TaskResponse { id, payload }) => {
                            let Some(item) = pending.pop_front() else {
                                break IpcError::Protocol("没有对应请求的响应".into());
                            };
                            if !matches_response(&item, &id, &payload) {
                                break IpcError::Protocol(format!("响应与 {} 请求不匹配", item.method));
                            }
                            tracing::debug!(method = item.method, success = ?payload.get("success"), "daemon reply");
                            if let Some(reply) = item.reply {
                                let _ = reply.send(Ok(payload));
                            }
                        }
                        Err(error) => break error,
                    },
                    request = requests.recv(), if pending.len() < 64 => {
                        let Some(req) = request else { break IpcError::NotConnected; };
                        if req.reply.is_closed() { continue; }
                        tracing::debug!(method = req.method, "daemon request");
                        pending.push_back(Pending {
                            id: req.id, vm: req.vm, method: req.method,
                            deadline: Instant::now() + req.timeout, reply: Some(req.reply),
                        });
                        if !matches!(tokio::time::timeout(req.timeout, writer.send(req.wire)).await, Ok(Ok(()))) {
                            break IpcError::NotConnected;
                        }
                    }
                    _ = tokio::time::sleep_until(deadline) => {
                        let now = Instant::now();
                        if pending.iter().any(|item| item.reply.is_none() && now >= item.deadline) {
                            break IpcError::Protocol("超时请求未收到迟到的应答".into());
                        }
                        for item in pending.iter_mut().filter(|item| now >= item.deadline) {
                            if let Some(reply) = item.reply.take() {
                                let _ = reply.send(Err(IpcError::Timeout(item.method)));
                                item.deadline = now + Duration::from_secs(60);
                            }
                        }
                    }
                }
            };
            // Drop the old socket before another attempt can enter the single-client backlog.
            drop((reader, writer, pending, requests));
            if let Some(connection) = connection.upgrade() {
                let mut tx = connection.lock().await;
                *tx = None;
                let _ = events.send(DaemonEvent::Disconnected(error.to_string()));
            }
        });
        Ok(())
    }

    pub async fn is_connected(&self) -> bool {
        self.tx.lock().await.is_some()
    }

    pub async fn is_registered(&self, vm: &str) -> bool {
        self.registered.lock().await.contains(vm)
    }

    pub(crate) async fn registered_names(&self) -> HashSet<String> {
        self.registered.lock().await.clone()
    }

    async fn request<P: Serialize>(
        &self,
        method: &'static str,
        params: &P,
        ms: u64,
        vm: Option<&str>,
    ) -> Result<Value, IpcError> {
        let tx = self.tx.lock().await.clone().ok_or(IpcError::NotConnected)?;
        let id = Uuid::new_v4().to_string();
        let wire = serde_json::to_string(&Envelope {
            kind: "task",
            id: &id,
            method,
            params,
        })
        .map_err(|error| IpcError::Protocol(error.to_string()))?;
        let (reply, rx) = oneshot::channel();
        tx.send(Request {
            id,
            method,
            wire,
            vm: vm.map(str::to_owned),
            timeout: Duration::from_millis(ms),
            reply,
        })
        .await
        .map_err(|_| IpcError::NotConnected)?;
        rx.await.map_err(|_| IpcError::NotConnected)?
    }

    pub async fn vm_create(&self, id: &str) -> Result<(), IpcError> {
        check_id(id, false)?;
        finish(
            "vm.create",
            task!(self, "vm.create", 5000, Some(id), { vmname: &'a str = id })?,
        )?;
        self.registered.lock().await.insert(id.into());
        Ok(())
    }

    pub async fn vm_delete(&self, id: &str) -> Result<(), IpcError> {
        check_id(id, false)?;
        finish(
            "vm.delete",
            task!(self, "vm.delete", 5000, Some(id), { vmname: &'a str = id })?,
        )?;
        self.registered.lock().await.remove(id);
        Ok(())
    }

    pub async fn vm_rename(&self, id: &str, new: &str) -> Result<(), IpcError> {
        check_id(id, false)?;
        check_id(new, false)?;
        finish(
            "vm.rename",
            task!(self, "vm.rename", 5000, Some(id), {
                vmname: &'a str = id, newvmname: &'a str = new,
            })?,
        )?;
        let mut names = self.registered.lock().await;
        names.remove(id);
        names.insert(new.into());
        Ok(())
    }

    pub async fn vm_start(&self, id: &str, reboot: bool) -> Result<(), IpcError> {
        check_id(id, false)?;
        #[derive(Serialize)]
        struct Params<'a> {
            vmname: &'a str,
            #[serde(skip_serializing_if = "Option::is_none")]
            isrebooting: Option<&'static str>,
        }
        finish(
            "vm.start",
            self.request(
                "vm.start",
                &Params {
                    vmname: id,
                    isrebooting: reboot.then_some("True"),
                },
                5000,
                Some(id),
            )
            .await?,
        )
    }

    pub async fn vm_destroy(&self, id: &str) -> Result<(), IpcError> {
        check_id(id, true)?;
        finish(
            "vm.destroy",
            task!(self, "vm.destroy", 15000, None, { vmname: &'a str = id })?,
        )
    }

    pub async fn fs_mkdir(
        &self,
        path: &str,
        user: &str,
        group: &str,
        mode: &str,
    ) -> Result<(), IpcError> {
        finish(
            "fs.mkdir",
            task!(self, "fs.mkdir", 3000, None, {
                directory: &'a str = path, username: &'a str = user, groupname: &'a str = group, mode: &'a str = mode,
            })?,
        )
    }

    pub async fn fs_mvdir(&self, id: &str, new: &str) -> Result<(), IpcError> {
        check_id(id, false)?;
        check_id(new, false)?;
        finish(
            "fs.mvdir",
            task!(self, "fs.mvdir", 3000, None, { dirname: &'a str = id, newdirname: &'a str = new })?,
        )
    }

    pub async fn fs_rmdir(&self, id: &str, kind: &str, recursive: bool) -> Result<(), IpcError> {
        check_id(id, true)?;
        if !matches!(kind, "vm" | "vtcon") {
            return Err(IpcError::Invalid("diretype"));
        }
        finish(
            "fs.rmdir",
            task!(self, "fs.rmdir", 9000, None, {
                vmname: &'a str = id, diretype: &'a str = kind, recursive: bool = recursive,
            })?,
        )
    }

    pub async fn fs_chmod(&self, path: &str, mode: &str) -> Result<(), IpcError> {
        finish(
            "fs.chmod",
            task!(self, "fs.chmod", 3000, None, { path: &'a str = path, mode: &'a str = mode })?,
        )
    }

    pub async fn fs_chown(&self, path: &str, user: &str, group: &str) -> Result<(), IpcError> {
        finish(
            "fs.chown",
            task!(self, "fs.chown", 3000, None, {
                path: &'a str = path, username: &'a str = user, groupname: &'a str = group,
            })?,
        )
    }

    pub async fn network_create_device(
        &self,
        device: &str,
        id: &str,
        _mtu: &str,
    ) -> Result<(), IpcError> {
        check_id(id, false)?;
        check_backend(device)?;
        finish(
            "network.create_device",
            task!(self, "network.create_device", 3000, None, {
                device: &'a str = device, vmname: &'a str = id,
            })?,
        )
    }

    pub async fn network_destroy_device(&self, device: &str) -> Result<(), IpcError> {
        check_backend(device)?;
        finish(
            "network.destroy_device",
            task!(self, "network.destroy_device", 3000, None, { ifname: &'a str = device })?,
        )
    }

    pub async fn network_attach_bridge(&self, bridge: &str, device: &str) -> Result<(), IpcError> {
        check_backend(device)?;
        if !super::super::config::pf_rules::valid_interface(bridge) {
            return Err(IpcError::Invalid("bridge"));
        }
        finish(
            "network.attach_bridge",
            task!(self, "network.attach_bridge", 6000, None, {
                bridge: &'a str = bridge, device: &'a str = device,
            })?,
        )
    }

    pub async fn pf_load_rules(&self, id: &str, kind: &str) -> Result<(), IpcError> {
        check_id(id, true)?;
        check_rule(kind)?;
        finish(
            "pf.load_rules",
            task!(self, "pf.load_rules", 6000, None, { vmname: &'a str = id, ruletype: &'a str = kind })?,
        )
    }

    pub async fn pf_unload_rules(&self, id: &str, kind: &str) -> Result<(), IpcError> {
        check_id(id, true)?;
        check_rule(kind)?;
        finish(
            "pf.unload_rules",
            task!(self, "pf.unload_rules", 6000, None, { vmname: &'a str = id, ruletype: &'a str = kind })?,
        )
    }

    pub async fn process_get_pid(&self, pattern: &str) -> Result<Option<u32>, IpcError> {
        let reply = task!(self, "process.get_pid", 3000, None, { pattern: &'a str = pattern })?;
        Ok(reply
            .get("pid")
            .and_then(Value::as_str)
            .and_then(|pid| pid.parse().ok())
            .filter(|&pid| pid > 0))
    }

    pub async fn process_kill_pid(&self, pid: u32, signal: &str) -> Result<(), IpcError> {
        if pid <= 1 || !matches!(signal, "-TERM" | "-SIGTERM" | "-SIGKILL") {
            return Err(IpcError::Invalid("signal/pid"));
        }
        finish(
            "process.kill_pid",
            task!(self, "process.kill_pid", 3000, None, { pid: String = pid.to_string(), signal: &'a str = signal })?,
        )
    }

    pub async fn service_restart(&self, service: &str) -> Result<(), IpcError> {
        if service != "dnsmasq" {
            return Err(IpcError::Invalid("service"));
        }
        finish(
            "service.restart",
            task!(self, "service.restart", 6000, None, { service: &'a str = service })?,
        )
    }

    pub async fn zfs_create_dataset(
        &self,
        kind: &str,
        id: &str,
        options: &str,
        mount: bool,
    ) -> Result<(), IpcError> {
        if kind == "vm" {
            check_id(id, true)?;
        }
        if !matches!(kind, "root" | "vm") || !valid_zfs_options(options) {
            return Err(IpcError::Invalid("ZFS 选项（仅支持 -o 属性=值）"));
        }
        finish(
            "zfs.create_dataset",
            task!(self, "zfs.create_dataset", 150000, None, {
                vmname: &'a str = id, zfstype: &'a str = kind, options: &'a str = options, mountpoint: bool = mount,
            })?,
        )
    }

    pub async fn zfs_create_zvol(
        &self,
        id: &str,
        disk: &str,
        size: u64,
        sparse: bool,
    ) -> Result<(), IpcError> {
        check_id(id, true)?;
        if !numbered_name(disk, "disk") || size == 0 {
            return Err(IpcError::Invalid("ZVOL"));
        }
        finish(
            "zfs.create_zvol",
            task!(self, "zfs.create_zvol", 15000, None, {
                vmname: &'a str = id, diskname: &'a str = disk, volsize: String = format!("{size}G"), sparse: bool = sparse,
            })?,
        )
    }

    pub async fn zfs_create_snapshot(&self, id: &str, suffix: &str) -> Result<(), IpcError> {
        check_id(id, true)?;
        if !suffix.is_empty()
            && (!snapshot_text(suffix)
                || suffix.len() > 100
                || !suffix.as_bytes()[0].is_ascii_alphanumeric())
        {
            return Err(IpcError::Invalid("快照后缀"));
        }
        finish(
            "zfs.create_snapshot",
            task!(self, "zfs.create_snapshot", 15000, None, {
                vmname: &'a str = id, suffix: &'a str = suffix,
            })?,
        )
    }

    pub async fn zfs_destroy_snapshot(&self, id: &str, snapshot: &str) -> Result<(), IpcError> {
        self.change_snapshot(id, snapshot, false).await
    }

    pub async fn zfs_rollback_snapshot(&self, id: &str, snapshot: &str) -> Result<(), IpcError> {
        self.change_snapshot(id, snapshot, true).await
    }

    async fn change_snapshot(
        &self,
        id: &str,
        snapshot: &str,
        rollback: bool,
    ) -> Result<(), IpcError> {
        check_id(id, true)?;
        if !snapshot_text(snapshot) || snapshot.starts_with('-') {
            return Err(IpcError::Invalid("快照名"));
        }
        #[derive(Serialize)]
        struct Params<'a> {
            vmname: &'a str,
            snapshot: &'a str,
        }
        let method = if rollback {
            "zfs.rollback_snapshot"
        } else {
            "zfs.destroy_snapshot"
        };
        finish(
            method,
            self.request(
                method,
                &Params {
                    vmname: id,
                    snapshot,
                },
                15000,
                None,
            )
            .await?,
        )
    }

    pub async fn zfs_rename_dataset(&self, id: &str, new: &str) -> Result<(), IpcError> {
        check_id(id, false)?;
        check_id(new, false)?;
        finish(
            "zfs.rename_dataset",
            task!(self, "zfs.rename_dataset", 15000, None, {
                vmname: &'a str = id, newvmname: &'a str = new,
            })?,
        )
    }

    pub async fn zfs_set_property(
        &self,
        path: &str,
        property: &str,
        value: &str,
    ) -> Result<(), IpcError> {
        if !path.contains("/bhyvemgr/")
            || property != "volsize"
            || value
                .strip_suffix('G')
                .and_then(|n| n.parse::<u64>().ok())
                .is_none_or(|n| n == 0)
        {
            return Err(IpcError::Invalid("ZVOL 属性"));
        }
        finish(
            "zfs.set_property",
            task!(self, "zfs.set_property", 3000, None, {
                path: &'a str = path, property: &'a str = property, value: &'a str = value,
            })?,
        )
    }

    pub async fn zfs_destroy(
        &self,
        id: &str,
        kind: &str,
        disk: &str,
        recursive: bool,
    ) -> Result<(), IpcError> {
        self.zfs_destroy_with_force(id, kind, disk, recursive, false)
            .await
    }

    pub async fn zfs_destroy_with_force(
        &self,
        id: &str,
        kind: &str,
        disk: &str,
        recursive: bool,
        force: bool,
    ) -> Result<(), IpcError> {
        check_id(id, true)?;
        if !((kind == "vm" && disk.is_empty()) || (kind == "zvol" && numbered_name(disk, "disk"))) {
            return Err(IpcError::Invalid("ZFS 类型"));
        }
        finish(
            "zfs.destroy",
            task!(self, "zfs.destroy", 15000, None, {
                vmname: &'a str = id, zfstype: &'a str = kind, zfsdevice: &'a str = disk, recursive: bool = recursive, force: bool = force,
            })?,
        )
    }
}

fn decode(
    line: Option<Result<String, tokio_util::codec::LinesCodecError>>,
) -> Result<DaemonMessage, IpcError> {
    let line = line
        .ok_or(IpcError::NotConnected)?
        .map_err(|error| IpcError::Protocol(error.to_string()))?;
    parse_daemon_line(&line).map_err(|error| IpcError::Protocol(error.to_string()))
}

fn matches_response(pending: &Pending, id: &str, payload: &Value) -> bool {
    if !id.is_empty() {
        return id == pending.id;
    }
    if payload.get("error").and_then(Value::as_str) == Some("unknown command") {
        return true;
    }
    pending
        .vm
        .as_deref()
        .is_some_and(|vm| payload.get("vmname").and_then(Value::as_str) == Some(vm))
}

fn finish(method: &'static str, reply: Value) -> Result<(), IpcError> {
    if reply.get("success").and_then(Value::as_bool) == Some(true) {
        Ok(())
    } else if reply.get("error").and_then(Value::as_str) == Some("unknown command") {
        Err(IpcError::Unsupported(method))
    } else {
        Err(IpcError::Daemon(method))
    }
}

fn check_id(id: &str, strict: bool) -> Result<(), IpcError> {
    if if strict {
        daemon_safe_id(id)
    } else {
        valid_disk_id(id)
    } {
        Ok(())
    } else {
        Err(IpcError::Invalid("VM ID"))
    }
}

fn check_rule(kind: &str) -> Result<(), IpcError> {
    if matches!(kind, "nat" | "rdr" | "pass-in" | "pass-out") {
        Ok(())
    } else {
        Err(IpcError::Invalid("PF 规则类别"))
    }
}

fn numbered_name(value: &str, prefix: &str) -> bool {
    value
        .strip_prefix(prefix)
        .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
}

pub(crate) fn managed_backend(name: &str) -> bool {
    numbered_name(name, "tap") || numbered_name(name, "vmnet")
}

fn check_backend(name: &str) -> Result<(), IpcError> {
    if managed_backend(name) {
        Ok(())
    } else {
        Err(IpcError::Invalid("网卡后端"))
    }
}

fn snapshot_text(name: &str) -> bool {
    !name.is_empty()
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_.:-".contains(&b))
}

pub fn valid_zfs_options(options: &str) -> bool {
    let mut parts = options.split(' ');
    while let Some(flag) = parts.next() {
        let Some((key, value)) = parts.next().and_then(|item| item.split_once('=')) else {
            return false;
        };
        if flag != "-o"
            || key.is_empty()
            || value.is_empty()
            || matches!(key, "mountpoint" | "canmount" | "sharenfs" | "sharesmb")
            || !key
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b":_.".contains(&b))
            || !value
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_.:/-".contains(&b))
        {
            return false;
        }
    }
    true
}
