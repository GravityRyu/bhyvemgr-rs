use std::io::Write;
use std::net::Ipv4Addr;
use std::process::{Command, Stdio};

use crate::config::app_conf::AppConfig;
use crate::model::device::BhyveDevice;
use crate::model::vm::{VmSession, valid_disk_id};

pub fn launch_vnc(cfg: &AppConfig, vm: &VmSession) -> Result<(), String> {
    let disp = vm
        .bhyve
        .devices
        .iter()
        .find_map(|d| match d {
            BhyveDevice::Display(disp) => Some(disp),
            _ => None,
        })
        .ok_or_else(|| "当前虚拟机未配置 Display (fbuf) 设备".to_string())?;

    let target = if disp.tcp.starts_with("unix:") {
        disp.tcp.trim_start_matches("unix:").to_string()
    } else if disp.tcp.is_empty() {
        "127.0.0.1::5900".to_owned()
    } else if disp.tcp.parse::<u16>().is_ok() {
        format!("127.0.0.1::{}", disp.tcp)
    } else if let Some((host, port)) = disp
        .tcp
        .rsplit_once(':')
        .filter(|(_, port)| port.parse::<u16>().is_ok())
    {
        format!("{host}::{port}")
    } else {
        disp.tcp.clone()
    };

    let mut child = Command::new(&cfg.vncviewer_cmd)
        .arg(&target)
        .spawn()
        .map_err(|e| format!("启动 vncviewer 失败: {e}"))?;
    std::thread::spawn(move || child.wait());
    Ok(())
}

pub fn rdp_host(vm: &VmSession) -> &str {
    if vm.meta.ipaddress.is_empty() {
        &vm.vm_id
    } else {
        &vm.meta.ipaddress
    }
}

pub fn launch_rdp(
    cfg: &AppConfig,
    vm: &VmSession,
    username: &str,
    password: &str,
    resolution: &str,
) -> Result<(), String> {
    let host = rdp_host(vm);
    if host.parse::<Ipv4Addr>().is_err() && (host != vm.vm_id || !valid_disk_id(host)) {
        return Err("无效的 RDP 地址".into());
    }
    if username.trim().is_empty() || username.contains(['\r', '\n', '\0']) {
        return Err("请输入有效的 RDP 用户名".into());
    }
    if password.len() > 510 || password.contains(['\r', '\n', '\0']) {
        return Err("RDP 密码不能包含换行或超过 510 字节".into());
    }
    let (width, height) = resolution.split_once('x').ok_or("RDP 分辨率无效")?;
    let width: u16 = width.parse().map_err(|_| "RDP 宽度无效")?;
    let height: u16 = height.parse().map_err(|_| "RDP 高度无效")?;
    if width == 0 || height == 0 {
        return Err("RDP 分辨率无效".into());
    }
    let extra: Vec<_> = cfg.xfreerdp_args.split_ascii_whitespace().collect();
    if extra.iter().any(|arg| {
        let key = arg
            .trim_start_matches(['/', '-'])
            .split([':', '='])
            .next()
            .unwrap_or_default();
        ["p", "gp", "pth", "gateway", "args-from", "from-stdin"]
            .iter()
            .any(|reserved| key.eq_ignore_ascii_case(reserved))
    }) {
        return Err("请在连接窗口输入凭据；额外参数不可指定密码或凭据来源".into());
    }
    let mut child = Command::new(&cfg.xfreerdp_cmd)
        .args([
            format!("/u:{username}"),
            format!("/v:{host}"),
            format!("/w:{width}"),
            format!("/h:{height}"),
            format!("/t:Bhyve - {}", vm.display_name()),
        ])
        .args(extra)
        .arg("/from-stdin:force")
        .stdin(Stdio::piped())
        .spawn()
        .map_err(|e| format!("启动 xfreerdp3 失败: {e}"))?;
    let input = {
        let mut stdin = child.stdin.take().expect("piped stdin");
        stdin
            .write_all(password.as_bytes())
            .and_then(|()| stdin.write_all(b"\n"))
    };
    std::thread::spawn(move || child.wait());
    input.map_err(|e| format!("传递 FreeRDP 密码失败: {e}"))
}
