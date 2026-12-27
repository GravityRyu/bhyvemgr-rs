use bhyvemgr_core::ipc::client::{BhyvemgrdClient, DaemonEvent, IpcError};
use serde_json::{Value, json};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixListener;

async fn send(writer: &mut (impl AsyncWriteExt + Unpin), message: Value) {
    writer
        .write_all(format!("{message}\n").as_bytes())
        .await
        .unwrap();
}

#[tokio::test]
async fn serializes_typed_requests_and_routes_interleaved_events() {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("s");
    let listener = UnixListener::bind(&socket).unwrap();
    let server = tokio::spawn(async move {
        let (socket, _) = listener.accept().await.unwrap();
        let (read, mut write) = socket.into_split();
        let mut lines = BufReader::new(read).lines();
        send(
            &mut write,
            json!({"type":"snapshot","vms":{"legacy-vm":{"state":"vmPowerOff"}}}),
        )
        .await;
        let expected = [
            (
                "fs.mkdir",
                json!({"directory":"/DATA/bhyvemgr/test/vtcon","username":"kami","groupname":"bhyvemgrd","mode":"750"}),
            ),
            (
                "fs.mvdir",
                json!({"dirname":"legacy-vm","newdirname":"test"}),
            ),
            (
                "fs.rmdir",
                json!({"vmname":"test","diretype":"vtcon","recursive":true}),
            ),
            (
                "fs.chmod",
                json!({"path":"/DATA/bhyvemgr/test/vnc.sock","mode":"750"}),
            ),
            (
                "fs.chown",
                json!({"path":"/DATA/bhyvemgr/test/vnc.sock","username":"kami","groupname":"bhyvemgrd"}),
            ),
            (
                "network.create_device",
                json!({"vmname":"test","device":"tap7"}),
            ),
            (
                "network.attach_bridge",
                json!({"bridge":"bhyve0","device":"tap7"}),
            ),
            ("network.destroy_device", json!({"ifname":"tap7"})),
            (
                "pf.load_rules",
                json!({"vmname":"test","ruletype":"pass-in"}),
            ),
            ("pf.unload_rules", json!({"vmname":"test","ruletype":"rdr"})),
            ("process.get_pid", json!({"pattern":"^bhyve: test$"})),
            (
                "process.kill_pid",
                json!({"pid":"1234","signal":"-SIGTERM"}),
            ),
            ("service.restart", json!({"service":"dnsmasq"})),
            (
                "vm.rename",
                json!({"vmname":"legacy-vm","newvmname":"test"}),
            ),
            ("vm.create", json!({"vmname":"test2"})),
            ("vm.start", json!({"vmname":"test2","isrebooting":"True"})),
            ("vm.destroy", json!({"vmname":"test2"})),
            ("vm.delete", json!({"vmname":"test2"})),
            (
                "zfs.create_dataset",
                json!({"zfstype":"vm","vmname":"test","options":"-o compress=lz4","mountpoint":false}),
            ),
            (
                "zfs.create_zvol",
                json!({"diskname":"disk0","sparse":true,"vmname":"test","volsize":"2G"}),
            ),
            (
                "zfs.create_snapshot",
                json!({"vmname":"test","suffix":"before"}),
            ),
            (
                "zfs.destroy_snapshot",
                json!({"vmname":"test","snapshot":"before"}),
            ),
            (
                "zfs.rollback_snapshot",
                json!({"vmname":"test","snapshot":"before"}),
            ),
            (
                "zfs.rename_dataset",
                json!({"vmname":"test","newvmname":"new"}),
            ),
            (
                "zfs.set_property",
                json!({"path":"DATA/bhyvemgr/test/disk0","property":"volsize","value":"3G"}),
            ),
            (
                "zfs.destroy",
                json!({"vmname":"test","zfstype":"vm","zfsdevice":"","recursive":true,"force":false}),
            ),
        ];
        for (method, params) in expected {
            let req: Value =
                serde_json::from_str(&lines.next_line().await.unwrap().unwrap()).unwrap();
            assert_eq!(req["type"], "task");
            assert!(
                req["id"]
                    .as_str()
                    .is_some_and(|id| uuid::Uuid::parse_str(id).is_ok())
            );
            assert_eq!(req["method"], method);
            assert_eq!(req["params"], params);
            let reply = match method {
                "vm.start" => {
                    send(&mut write, json!({"type":"event","event":"vm_state_changed","vmname":"test","state":"vmHalted"})).await;
                    json!({"type":"event","event":"vm_state_keep","vmname":params["vmname"],"success":true})
                }
                "vm.rename" | "vm.create" | "vm.delete" => {
                    json!({"type":"task","vmname":params["vmname"],"success":true})
                }
                "process.get_pid" => {
                    json!({"type":"task","id":req["id"],"success":false,"pid":"-1"})
                }
                _ => json!({"type":"task","id":req["id"],"success":true}),
            };
            send(&mut write, reply).await;
        }
    });
    let c = BhyvemgrdClient::new();
    let mut events = c.subscribe();
    c.connect(socket.to_str()).await.unwrap();
    assert!(
        matches!(events.recv().await.unwrap(), DaemonEvent::Snapshot(vms) if vms[0].vmname == "legacy-vm")
    );
    c.fs_mkdir("/DATA/bhyvemgr/test/vtcon", "kami", "bhyvemgrd", "750")
        .await
        .unwrap();
    c.fs_mvdir("legacy-vm", "test").await.unwrap();
    c.fs_rmdir("test", "vtcon", true).await.unwrap();
    c.fs_chmod("/DATA/bhyvemgr/test/vnc.sock", "750")
        .await
        .unwrap();
    c.fs_chown("/DATA/bhyvemgr/test/vnc.sock", "kami", "bhyvemgrd")
        .await
        .unwrap();
    c.network_create_device("tap7", "test", "").await.unwrap();
    c.network_attach_bridge("bhyve0", "tap7").await.unwrap();
    c.network_destroy_device("tap7").await.unwrap();
    c.pf_load_rules("test", "pass-in").await.unwrap();
    c.pf_unload_rules("test", "rdr").await.unwrap();
    assert_eq!(c.process_get_pid("^bhyve: test$").await.unwrap(), None);
    c.process_kill_pid(1234, "-SIGTERM").await.unwrap();
    c.service_restart("dnsmasq").await.unwrap();
    c.vm_rename("legacy-vm", "test").await.unwrap();
    c.vm_create("test2").await.unwrap();
    c.vm_start("test2", true).await.unwrap();
    assert!(
        matches!(events.recv().await.unwrap(), DaemonEvent::VmStateChanged { vmname, .. } if vmname == "test")
    );
    c.vm_destroy("test2").await.unwrap();
    c.vm_delete("test2").await.unwrap();
    c.zfs_create_dataset("vm", "test", "-o compress=lz4", false)
        .await
        .unwrap();
    c.zfs_create_zvol("test", "disk0", 2, true).await.unwrap();
    c.zfs_create_snapshot("test", "before").await.unwrap();
    c.zfs_destroy_snapshot("test", "before").await.unwrap();
    c.zfs_rollback_snapshot("test", "before").await.unwrap();
    c.zfs_rename_dataset("test", "new").await.unwrap();
    c.zfs_set_property("DATA/bhyvemgr/test/disk0", "volsize", "3G")
        .await
        .unwrap();
    c.zfs_destroy("test", "vm", "", true).await.unwrap();
    server.await.unwrap();
}

#[tokio::test]
async fn late_reply_is_consumed_and_a_mismatched_id_disconnects() {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("s");
    let listener = UnixListener::bind(&socket).unwrap();
    let server = tokio::spawn(async move {
        let (socket, _) = listener.accept().await.unwrap();
        let (read, mut write) = socket.into_split();
        let mut lines = BufReader::new(read).lines();
        send(&mut write, json!({"type":"snapshot","vms":{}})).await;
        let one: Value = serde_json::from_str(&lines.next_line().await.unwrap().unwrap()).unwrap();
        tokio::time::sleep(Duration::from_millis(3100)).await;
        send(
            &mut write,
            json!({"type":"task","id":one["id"],"success":true,"pid":"101"}),
        )
        .await;
        let two: Value = serde_json::from_str(&lines.next_line().await.unwrap().unwrap()).unwrap();
        send(
            &mut write,
            json!({"type":"task","id":two["id"],"success":true,"pid":"202"}),
        )
        .await;
        lines.next_line().await.unwrap().unwrap();
        send(
            &mut write,
            json!({"type":"task","id":"mismatch","success":true,"pid":"303"}),
        )
        .await;
    });
    let client = BhyvemgrdClient::new();
    let mut events = client.subscribe();
    client.connect(socket.to_str()).await.unwrap();
    events.recv().await.unwrap();
    assert!(matches!(
        client.process_get_pid("^one$").await,
        Err(IpcError::Timeout("process.get_pid"))
    ));
    assert_eq!(client.process_get_pid("^two$").await.unwrap(), Some(202));
    assert!(client.process_get_pid("^three$").await.is_err());
    assert!(
        matches!(events.recv().await.unwrap(), DaemonEvent::Disconnected(reason) if reason.contains("不匹配"))
    );
    server.await.unwrap();
}

#[tokio::test]
async fn escalating_an_unresponsive_graceful_stop_uses_the_same_job() {
    exercise_stop(false, None, false, false).await;
}

#[tokio::test]
async fn direct_force_stops_the_current_pid() {
    exercise_stop(true, Some(5555), false, false).await;
}

#[tokio::test]
async fn stale_pid_is_never_signaled() {
    exercise_stop(true, Some(5556), false, false).await;
}

#[tokio::test]
async fn force_signal_error_is_reported_if_guest_remains() {
    exercise_stop(true, Some(5555), true, false).await;
}

#[tokio::test]
async fn force_signal_error_is_ignored_if_guest_has_exited() {
    exercise_stop(true, Some(5555), true, true).await;
}

#[tokio::test]
async fn replaced_pid_after_escalation_is_never_signaled() {
    exercise_stop(false, Some(5555), false, true).await;
}

async fn exercise_stop(
    force: bool,
    expected_pid: Option<u32>,
    signal_error: bool,
    replace_or_exit: bool,
) {
    use bhyvemgr_core::config::app_conf::AppConfig;
    use bhyvemgr_core::model::vm::VmSession;
    use bhyvemgr_core::sys::lifecycle::stop_vm_with_escalation;
    use tokio::sync::oneshot;

    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("daemon.sock");
    let listener = UnixListener::bind(&socket).unwrap();
    let (term_sent, escalate) = oneshot::channel();
    let server = tokio::spawn(async move {
        let (socket, _) = listener.accept().await.unwrap();
        let (read, mut write) = socket.into_split();
        let mut lines = BufReader::new(read).lines();
        send(&mut write, json!({"type":"snapshot","vms":{}})).await;
        let mut term_sent = Some(term_sent);
        let mut current = Some(5555);
        let mut signals = Vec::new();
        while let Some(line) = lines.next_line().await.unwrap() {
            let req: Value = serde_json::from_str(&line).unwrap();
            let mut reply = json!({"type":"task","id":req["id"],"success":true});
            match req["method"].as_str().unwrap() {
                "process.get_pid" => {
                    reply["success"] = json!(current.is_some());
                    reply["pid"] = json!(current.map_or("-1".into(), |pid| pid.to_string()));
                }
                "process.kill_pid" => {
                    assert_eq!(req["params"]["pid"], "5555");
                    let signal = req["params"]["signal"].as_str().unwrap();
                    signals.push(signal.to_owned());
                    match signal {
                        "-SIGTERM" => {
                            assert!(!force);
                            if replace_or_exit {
                                current = Some(5556);
                            }
                            term_sent.take().unwrap().send(()).unwrap();
                        }
                        "-SIGKILL" => {
                            assert!(!replace_or_exit || signal_error);
                            if !signal_error || replace_or_exit {
                                current = None;
                            }
                            reply["success"] = json!(!signal_error);
                        }
                        other => panic!("unexpected signal {other}"),
                    }
                }
                other => panic!("unexpected method {other}"),
            }
            send(&mut write, reply).await;
        }
        if expected_pid == Some(5556) {
            assert!(signals.is_empty());
        } else if force {
            assert_eq!(signals, ["-SIGKILL"]);
        } else if replace_or_exit {
            assert_eq!(signals, ["-SIGTERM"]);
        } else {
            assert_eq!(signals, ["-SIGTERM", "-SIGKILL"]);
        }
    });
    let client = BhyvemgrdClient::new();
    client.connect(socket.to_str()).await.unwrap();
    let cfg = AppConfig {
        vm_path: dir.path().display().to_string(),
        ..AppConfig::default()
    };
    let mut vm = VmSession::orphan("testescalate".into());
    vm.pid = expected_pid;
    let result = tokio::time::timeout(
        Duration::from_secs(3),
        stop_vm_with_escalation(&client, &cfg, &vm, force, async {
            escalate.await.unwrap();
        }),
    )
    .await
    .unwrap();
    assert_eq!(
        result.is_err(),
        expected_pid == Some(5556)
            || (signal_error && !replace_or_exit)
            || (!force && replace_or_exit)
    );
    drop(client);
    server.await.unwrap();
}
