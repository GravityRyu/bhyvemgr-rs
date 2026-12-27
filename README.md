# BhyveMgr-RS 0.2.4

FreeBSD 的中文 bhyve 管理器。使用 iced 0.14、tiny-skia 和 KDE Breeze 风格界面，仅支持原生 Wayland。主题默认通过 dark-light 3 跟随桌面；支持手动深、浅色。大写显示名与守护进程使用的小写 VM ID 分开存储。

## 构建与运行

使用 Rust 1.88 或更新版，在 FreeBSD 上安装 `wayland`、`libxkbcommon`、`fontconfig` 和支持简体中文的字体（如 `noto-sans-sc`）。安装并配置官方 `bhyvemgrd`，让桌面用户具备访问 daemon socket 的权限。两个 GUI 共用同一套 VM 文件；切换时先关掉当前 GUI，因为守护进程一次只为一个客户端服务。

```sh
cargo test --workspace --locked
cargo build --release --workspace --locked

# 以 root 安装到系统目录
install -m 0755 target/release/bhyvemgr-ui /usr/local/bin/bhyvemgr-ui
install -m 0644 bhyvemgr-rs.desktop /usr/local/share/applications/
install -d -m 0755 /usr/local/share/icons/hicolor/scalable/apps
install -m 0644 bhyvemgr-rs.svg /usr/local/share/icons/hicolor/scalable/apps/
```

在 Plasma Wayland 的应用菜单打开 **BhyveMgr-RS 虚拟机管理器**。应用读取 `~/.config/bhyvemgr/gui.conf` 和 `/usr/local/etc/bhyvemgrd/common.conf`，以 `common.conf` 中的 VM 根路径为准。设置中修改根路径后，需要重启守护进程并重新打开客户端。

- VNC、RDP、QCOW2 转换、swtpm 分别使用 `tigervnc-viewer`、`freerdp3`、`qemu-tools` 和 `swtpm`。FreeRDP 从 stdin 读取密码。
- PF 和 dnsmasq 沿用原版的 anchors 和记录目录，启用前需要宿主机配置对应服务。
- 现有旧式 ID 可以继续正常启停，PF、快照、强制关机和删除需要先将 ID 改为纯字母数字。守护进程 1.2 对新版重命名命令返回 `unknown command` 时，使用本地目录或 ZFS 重命名与守护进程注册操作作为兼容路径；本地 ZFS 重命名需要相应权限。
- 强制关机针对已核验的 bhyve 进程执行终止操作，并等待虚拟机退出。使用强制关机会导致来宾系统无法正常完成关机流程，应优先尝试正常关机。
- 计算与固件页展示 bhyve 的处理器拓扑。旧版向导生成的多核配置若遗漏了 sockets=1，启动前会自动补齐该值，并保留原配置内容。
- 递归 ZFS 快照的回滚只作用于 VM 父数据集，子 ZVOL 的磁盘内容不会回滚。

网卡连接方式在新建向导及 PCI 网卡编辑中设置。可选择宿主机已有的网桥（桥接）、独立 TAP（不加入网桥）或自动选择。旧配置的自动模式仅将首张网卡桥接到全局默认网桥，其余网卡使用独立 TAP。仅在虚拟机关机时变更连接方式。

上游参考：[BhyveMgr](https://github.com/alonsobsd/bhyvemgr)、[BhyveMgrd](https://github.com/alonsobsd/bhyvemgrd)。

## FreeBSD Ports 骨架

`ports/sysutils/bhyvemgr-rs` 使用工作区生成的本地源码包。修改源码包后更新 `distinfo`：

```sh
mkdir -p distfiles
bsdtar -cJf distfiles/bhyvemgr-rs-0.2.4.tar.xz -s ',^,bhyvemgr-rs-0.2.4/,' \
    Cargo.toml Cargo.lock README.md LICENSE bhyvemgr-rs.desktop bhyvemgr-rs.svg crates vendor
make -C ports/sysutils/bhyvemgr-rs DISTDIR="$PWD/distfiles" BATCH=yes makesum
make -C ports/sysutils/bhyvemgr-rs DISTDIR="$PWD/distfiles" BATCH=yes stage
make -C ports/sysutils/bhyvemgr-rs DISTDIR="$PWD/distfiles" BATCH=yes check-plist
make -C ports/sysutils/bhyvemgr-rs DISTDIR="$PWD/distfiles" BATCH=yes package
```

## 验证

- `cargo test --workspace --locked`：配置往返与资源分配、CPU 拓扑与旧版配置修复、PF 渲染、IPC 线协议和模拟守护进程。
- FreeBSD ZFS 实机测试（需独占 socket，先关掉 GUI）：`cargo test -p bhyvemgr-core --test live_freebsd --locked -- --ignored --nocapture`。只创建、操作和清理随机 ID 的临时 VM，同时验证首张默认网卡和第二张显式桥接网卡的 TAP 生存周期。
- 无窗口界面截图测试（默认忽略）：`BHYVEMGR_LAYOUT_REPORTS="$PWD/reports/layout" cargo test -p bhyvemgr-ui --locked headless_layout_screenshots -- --ignored`。输出 PNG 供人工检查。
- 向导实机测试（默认忽略，需独占 FreeBSD 守护进程 socket 并关闭其他 GUI）：`cargo test -p bhyvemgr-ui --locked wizard_creates_multicore_vm_and_force_stops_without_deleting_disk -- --ignored --nocapture`。创建唯一命名的临时虚拟机，验证多核启动、强制关机及磁盘保留，并清理该测试虚拟机。
- 网卡实机测试（默认忽略，需独占守护进程 socket、关闭其他 GUI 并有现存的网桥）：`cargo test -p bhyvemgr-ui --locked wizard_bridges_tap_and_edits_attachment -- --ignored --nocapture`。验证新建显式桥接网卡、切换到独立 TAP 再切回桥接后的保存、启动及实际网桥成员。
- 目前在 FreeBSD 15.1 amd64、KDE Wayland 和官方 `bhyvemgrd 1.2.0` 上验证。1.3 协议依据官方源代码和仿真测试；14.3、aarch64、真实来宾的 PF/dnsmasq/swtpm/RDP 联调及 `poudriere testport` 尚未验收。
