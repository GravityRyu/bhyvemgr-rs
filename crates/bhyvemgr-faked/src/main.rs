use std::collections::{BTreeMap, VecDeque};
use std::io;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::time::Duration;

use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};
use tokio::time::Instant;

type Vms = BTreeMap<String, Vm>;

struct Vm {
    state: &'static str,
    pid: Option<u32>,
}

struct Exit {
    deadline: Instant,
    vm: String,
    state: &'static str,
}

#[tokio::main]
async fn main() -> io::Result<()> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let Some(path) = args.first() else {
        eprintln!("usage: bhyvemgr-faked <socket> [vm_id ...]");
        std::process::exit(2);
    };
    // The simulator only touches its own socket. It never invokes host commands.
    let listener = UnixListener::bind(path)?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    let mut vms = args[1..]
        .iter()
        .map(|id| (id.clone(), stopped()))
        .collect::<Vms>();
    let mut exits = VecDeque::new();
    let mut next_pid = 20000;
    let exit = match std::env::var("BHYVEMGR_FAKE_EXIT").ok().as_deref() {
        Some("reboot") => Some("vmRebooted"),
        Some("poweroff") => Some("vmPowerOff"),
        Some("fault") => Some("vmTripleFault"),
        Some("exception") => Some("vmException"),
        _ => None,
    };
    let stop = tokio::signal::ctrl_c();
    tokio::pin!(stop);
    eprintln!("bhyvemgr-faked listening on {path}");
    loop {
        tokio::select! {
            signal = &mut stop => { signal?; break; }
            accepted = listener.accept() => {
                let (socket, _) = accepted?;
                tokio::select! {
                    signal = &mut stop => { signal?; break; }
                    result = serve(socket, &mut vms, &mut exits, &mut next_pid, exit) => {
                        if let Err(error) = result { eprintln!("client ended: {error}"); }
                    }
                }
            }
        }
    }
    if Path::new(path).exists() {
        std::fs::remove_file(path)?;
    }
    Ok(())
}

fn stopped() -> Vm {
    Vm {
        state: "vmPowerOff",
        pid: None,
    }
}

async fn serve(
    socket: UnixStream,
    vms: &mut Vms,
    exits: &mut VecDeque<Exit>,
    next_pid: &mut u32,
    guest_exit: Option<&'static str>,
) -> io::Result<()> {
    let (read, mut write) = socket.into_split();
    let mut lines = BufReader::new(read).lines();
    let snapshot = vms
        .iter()
        .map(|(name, vm)| (name.clone(), json!({"state": vm.state})))
        .collect::<BTreeMap<_, _>>();
    send(&mut write, json!({"type": "snapshot", "vms": snapshot})).await?;
    loop {
        let wake = exits.front().map_or_else(
            || Instant::now() + Duration::from_secs(86400),
            |exit| exit.deadline,
        );
        tokio::select! {
            line = lines.next_line() => {
                let Some(line) = line? else { return Ok(()) };
                let request = serde_json::from_str::<Value>(&line)
                    .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
                let reply = respond(&request, vms, exits, next_pid, guest_exit);
                send(&mut write, reply).await?;
            }
            _ = tokio::time::sleep_until(wake) => {
                if let Some(exit) = exits.pop_front() {
                    if let Some(vm) = vms.get_mut(&exit.vm) {
                        vm.pid = None;
                        vm.state = exit.state;
                        send(&mut write, json!({"type": "event", "event": "vm_state_changed", "vmname": exit.vm, "state": exit.state})).await?;
                    }
                }
            }
        }
    }
}

async fn send(write: &mut (impl AsyncWriteExt + Unpin), message: Value) -> io::Result<()> {
    // Lazarus fpjson separates fields with whitespace. Formatting should not affect clients.
    let mut line = String::from("{ ");
    let mut fields = message
        .as_object()
        .expect("server sends objects")
        .iter()
        .peekable();
    while let Some((key, value)) = fields.next() {
        line.push_str(&format!("{} : {}", json!(key), value));
        if fields.peek().is_some() {
            line.push_str(", ");
        }
    }
    line.push_str(" }\n");
    write.write_all(line.as_bytes()).await
}

fn respond(
    request: &Value,
    vms: &mut Vms,
    exits: &mut VecDeque<Exit>,
    next_pid: &mut u32,
    guest_exit: Option<&'static str>,
) -> Value {
    let id = &request["id"];
    let method = request["method"].as_str().unwrap_or("");
    let params = &request["params"];
    let vm = params["vmname"].as_str().unwrap_or("");
    let new = params["newvmname"].as_str().unwrap_or("");
    if std::env::var_os("BHYVEMGR_FAKE_TRACE").is_some() {
        eprintln!("{method} {params}");
    }
    let task = |success| json!({"type": "task", "id": id, "action": method, "success": success});
    let vm_reply = |success| json!({"type": "task", "vmname": vm, "success": success});
    let enqueue = |exits: &mut VecDeque<Exit>, vm: &str, state, ms| {
        exits.retain(|exit| exit.vm != vm);
        exits.push_back(Exit {
            deadline: Instant::now() + Duration::from_millis(ms),
            vm: vm.into(),
            state,
        });
        exits.make_contiguous().sort_by_key(|exit| exit.deadline);
    };
    match method {
        "vm.create" => {
            if vms.contains_key(vm) {
                vm_reply(false)
            } else {
                vms.insert(vm.into(), stopped());
                vm_reply(true)
            }
        }
        "vm.delete" => vm_reply(vms.remove(vm).is_some()),
        "vm.rename" => {
            let changed = if !vms.contains_key(new) {
                vms.remove(vm).is_some_and(|entry| {
                    vms.insert(new.into(), entry);
                    true
                })
            } else {
                false
            };
            json!({"type": "task", "vmname": vm, "newvmname": new, "success": changed})
        }
        "vm.start" => {
            let reboot = params["isrebooting"] == "True";
            let started = vms
                .get_mut(vm)
                .filter(|entry| entry.pid.is_none())
                .is_some_and(|entry| {
                    entry.pid = Some(*next_pid);
                    *next_pid += 1;
                    entry.state = "vmRunning";
                    if let Some(exit) = guest_exit.filter(|exit| !reboot || *exit != "vmRebooted") {
                        enqueue(exits, vm, exit, 800);
                    }
                    true
                });
            json!({"type": "event", "event": if reboot { "vm_state_keep" } else { "vm_state_init" }, "vmname": vm, "success": started})
        }
        "vm.destroy" => {
            if vms.get(vm).is_some_and(|entry| entry.pid.is_some()) {
                enqueue(exits, vm, "vmExited", 80);
            }
            task(vms.contains_key(vm))
        }
        "process.get_pid" => {
            let pattern = params["pattern"].as_str().unwrap_or("");
            let pid = vms.iter().find_map(|(id, vm)| {
                pattern
                    .starts_with(&format!("^bhyve: {id}$"))
                    .then_some(vm.pid)
                    .flatten()
            });
            let mut reply = task(pid.is_some());
            reply["pid"] = json!(pid.map_or_else(|| "-1".into(), |pid| pid.to_string()));
            reply
        }
        "process.kill_pid" => {
            let pid = params["pid"]
                .as_str()
                .and_then(|pid| pid.parse::<u32>().ok());
            let target = vms.iter().find(|(_, vm)| pid.is_some() && vm.pid == pid);
            if let Some((id, _)) = target {
                enqueue(exits, id, "vmPowerOff", 120);
            }
            task(target.is_some())
        }
        "fs.chmod"
        | "fs.chown"
        | "fs.mkdir"
        | "fs.mvdir"
        | "fs.rmdir"
        | "network.attach_bridge"
        | "network.create_device"
        | "network.destroy_device"
        | "pf.load_rules"
        | "pf.unload_rules"
        | "service.restart"
        | "zfs.create_dataset"
        | "zfs.create_snapshot"
        | "zfs.create_zvol"
        | "zfs.set_property"
        | "zfs.destroy"
        | "zfs.destroy_snapshot"
        | "zfs.rename_dataset"
        | "zfs.rollback_snapshot" => task(true),
        _ => json!({"success": false, "error": "unknown command"}),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bhyvemgr_core::ipc::client::{BhyvemgrdClient, DaemonEvent};

    #[tokio::test]
    async fn reconnects_and_follows_guest_reboot() {
        tokio::time::timeout(Duration::from_secs(8), async {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("daemon.sock");
            let listener = UnixListener::bind(&path).unwrap();
            let server = tokio::spawn(async move {
                let mut vms = Vms::new();
                let mut exits = VecDeque::new();
                let mut next_pid = 20000;
                for _ in 0..2 {
                    let (stream, _) = listener.accept().await.unwrap();
                    serve(stream, &mut vms, &mut exits, &mut next_pid, Some("vmRebooted")).await.unwrap();
                }
            });
            let client = BhyvemgrdClient::new();
            let mut events = client.subscribe();
            client.connect(path.to_str()).await.unwrap();
            assert!(matches!(events.recv().await.unwrap(), DaemonEvent::Snapshot(vms) if vms.is_empty()));
            client.vm_create("test").await.unwrap();
            client.vm_start("test", false).await.unwrap();
            assert_eq!(client.process_get_pid("^bhyve: test$").await.unwrap(), Some(20000));
            assert!(matches!(events.recv().await.unwrap(), DaemonEvent::VmStateChanged { state, .. } if state == "vmRebooted"));
            assert_eq!(client.process_get_pid("^bhyve: test$").await.unwrap(), None);
            client.vm_start("test", true).await.unwrap();
            assert_eq!(client.process_get_pid("^bhyve: test$").await.unwrap(), Some(20001));

            // A queued client receives no snapshot until the active connection exits.
            let queued = BhyvemgrdClient::new();
            let mut queued_events = queued.subscribe();
            let mut connect = Box::pin(queued.connect(path.to_str()));
            assert!(tokio::time::timeout(Duration::from_millis(30), &mut connect).await.is_err());
            drop(events);
            drop(client);
            connect.await.unwrap();
            assert!(matches!(queued_events.recv().await.unwrap(), DaemonEvent::Snapshot(vms) if vms[0].state == "vmRunning"));
            queued.process_kill_pid(20001, "-SIGTERM").await.unwrap();
            assert!(matches!(queued_events.recv().await.unwrap(), DaemonEvent::VmStateChanged { state, .. } if state == "vmPowerOff"));
            queued.vm_rename("test", "finished").await.unwrap();
            queued.vm_delete("finished").await.unwrap();
            server.abort();
        }).await.expect("simulator scenario timed out");
    }
}
