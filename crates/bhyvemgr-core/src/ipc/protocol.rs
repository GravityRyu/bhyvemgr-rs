use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Serialize)]
pub(super) struct Envelope<'a, P> {
    #[serde(rename = "type")]
    pub kind: &'static str,
    pub id: &'a str,
    pub method: &'static str,
    pub params: &'a P,
}

#[derive(Debug, Clone, Deserialize)]
pub struct DaemonVmEntry {
    pub vmname: String,
    pub state: String,
    #[serde(default)]
    pub pid: Option<u32>,
}

#[derive(Debug, Clone)]
pub enum DaemonMessage {
    Snapshot(Vec<DaemonVmEntry>),
    VmStateChanged { vmname: String, state: String },
    TaskResponse { id: String, payload: Value },
}

pub fn parse_daemon_line(line: &str) -> Result<DaemonMessage, serde_json::Error> {
    let val: Value = serde_json::from_str(line)?;
    let invalid = |message| <serde_json::Error as serde::de::Error>::custom(message);
    let msg_type = val.get("type").and_then(Value::as_str).unwrap_or("");
    match msg_type {
        "task" | "" if val.get("success").and_then(Value::as_bool).is_some() => {
            let id = val
                .get("id")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            Ok(DaemonMessage::TaskResponse { id, payload: val })
        }
        "snapshot" => {
            let mut entries = Vec::new();
            if let Some(map) = val.get("vms").and_then(Value::as_object) {
                for (vmname, item) in map {
                    if let Some(state) = item.get("state").and_then(Value::as_str) {
                        entries.push(DaemonVmEntry {
                            vmname: vmname.clone(),
                            state: state.to_owned(),
                            pid: item
                                .get("pid")
                                .and_then(Value::as_u64)
                                .and_then(|pid| pid.try_into().ok()),
                        });
                    }
                }
            } else {
                return Err(invalid("snapshot.vms must be an object"));
            }
            Ok(DaemonMessage::Snapshot(entries))
        }
        "event" => {
            let ev = val.get("event").and_then(|v| v.as_str()).unwrap_or("");
            let vmname = val
                .get("vmname")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            match ev {
                "vm_state_init" | "vm_state_keep" => Ok(DaemonMessage::TaskResponse {
                    id: String::new(),
                    payload: val,
                }),
                "vm_state_changed" if !vmname.is_empty() => Ok(DaemonMessage::VmStateChanged {
                    vmname,
                    state: val
                        .get("state")
                        .and_then(Value::as_str)
                        .ok_or_else(|| invalid("state event missing state"))?
                        .to_owned(),
                }),
                _ => Err(invalid("unknown event")),
            }
        }
        _ => Err(invalid("unknown message")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_official_snapshot_and_idless_lifecycle_reply() {
        let message =
            parse_daemon_line(r#"{"type":"snapshot","vms":{"upstar":{"state":"vmRunning"}}}"#)
                .unwrap();
        let DaemonMessage::Snapshot(entries) = message else {
            panic!("expected snapshot")
        };
        assert_eq!(entries[0].vmname, "upstar");
        assert_eq!(entries[0].state, "vmRunning");

        let message = parse_daemon_line(
            r#"{"type":"event","event":"vm_state_init","success":false,"vmname":"upstar"}"#,
        )
        .unwrap();
        let DaemonMessage::TaskResponse { id, payload } = message else {
            panic!("expected command reply")
        };
        assert!(id.is_empty());
        assert_eq!(payload["success"], false);
    }
}
