//! 单实例守卫 + 首实例激活通道。
//!
//! 旧实现只用 `TcpListener::bind("127.0.0.1:49271")` 抢占端口，`Err` 即打印一行
//! stderr 后 `return`。当首个实例已把主窗口隐藏进托盘（并在闲置 180s 后被轻量模式
//! 回收 WebView 进程）而托盘图标又不可见时，用户再次双击快捷方式只会拉起一个立刻
//! 退出、毫无反馈的进程，表现为「程序打不开」，且只能结束进程或重启系统才能恢复。
//! GUI 子系统进程没有控制台，那行 stderr 对用户等同于不存在。
//!
//! 现在同一端口同时承担锁与激活通道：
//! - 首实例在接受连接后把主窗口带到前台（必要时重建被轻量模式销毁的窗口）；
//! - 第二实例拿到回执后才退出，因此「双击图标」与「窗口出现」重新对齐；
//! - 端口被占用但对端毫无响应时输出可见错误，而不是静默消失。
//! - 端口被其他程序的普通 TCP 连接占用（本地端点恰好是这个端口，没有本应用
//!   实例监听）时换下一个候选端口继续抢锁，不因此放弃单实例保护。
//! - 端口根本不可绑定（Windows 把地址划进了保留/排除端口段时 `bind` 返回
//!   WSAEACCES(10013)）时同样换下一个候选端口：这和「被占用」是两件事，旧逻辑
//!   却因为 `connect` 被黑洞成超时把它当成「既有实例不响应」，于是直接退出。
//!   需要固定地址时可用 `AM_LOCK_ADDR` 覆盖。
//!
//! Refs #4155.

use std::io::{ErrorKind, Read, Write};
use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream};
use std::time::Duration;

/// 默认单实例锁端口。沿用历史端口号，避免升级瞬间出现短暂双实例。
const DEFAULT_LOCK_PORT: u16 = 49271;

/// 默认端口不可绑定时的回退端口。
///
/// Windows 会把动态端口范围（49152-65535）里的某几段划给 `winnat` / `vmcompute`
/// 之类的服务（本机实测 49192-49291 整段被排除），落进去的地址一 `bind` 就是
/// WSAEACCES(10013)，而 `connect` 又被黑洞成超时。回退端口刻意取在动态端口范围
/// 之外，通常不会被系统划走；万一也撞上，还有下一个。
const FALLBACK_LOCK_PORTS: [u16; 4] = [25371, 25381, 25391, 25401];

/// 显式指定锁地址的环境变量（形如 `127.0.0.1:25371`）。仅在候选端口全不可用时才需要。
const LOCK_ADDR_ENV: &str = "AM_LOCK_ADDR";

const ACTIVATE_REQUEST: &[u8] = b"AM-ACTIVATE-V1\n";
const ACTIVATE_ACK: &[u8] = b"AM-OK-V1\n";
const ACTIVATE_FAIL: &[u8] = b"AM-FAIL-V1\n";

/// 第二实例连接既有实例的最长等待。
const CONNECT_TIMEOUT: Duration = Duration::from_millis(400);
/// 首实例唤起主窗口的最长等待：跨线程投递 + 可能的窗口重建。
const ACTIVATE_TIMEOUT: Duration = Duration::from_secs(15);
/// 单次请求/回执读写超时。
const IO_TIMEOUT: Duration = Duration::from_millis(1500);

/// 抢锁结果。
pub enum Acquired {
    /// 本进程是首个实例；listener 需交给 [`spawn_activation_listener`] 常驻接受激活请求。
    Primary(TcpListener),
    /// 已有实例在线，且主窗口已被成功带到前台。
    Activated,
    /// 没有任何候选地址抢到锁（全都被其他程序占用，或全都不可绑定）。照常启动，
    /// 只放弃这一轮的单实例保护：能打开比保护更优先。
    PrimaryWithoutLock(String),
    /// 端口被占用，但对端不响应本应用的激活请求（僵死实例或被其他程序占用）。
    Unresponsive(String),
}

/// 抢锁；未抢到时会尝试唤醒既有实例。
pub fn acquire() -> Acquired {
    acquire_with(
        &lock_addrs(),
        |addr| TcpListener::bind(addr),
        activate_existing_at,
    )
}

/// 依次在候选地址上抢锁。
///
/// bind 与激活探测都抽成参数，便于覆盖没法在测试里真实构造的系统级行为
/// （例如 Windows 把地址划进保留端口段后的 WSAEACCES，或对端 SYN 被黑洞成超时）。
fn acquire_with(
    addrs: &[SocketAddr],
    bind: impl Fn(SocketAddr) -> std::io::Result<TcpListener>,
    activate: impl Fn(SocketAddr) -> Result<(), ActivateFailure>,
) -> Acquired {
    if addrs.is_empty() {
        return Acquired::PrimaryWithoutLock("没有可用的候选锁地址".to_string());
    }

    let mut failures: Vec<String> = Vec::new();
    for addr in addrs {
        match bind(*addr) {
            Ok(listener) => return Acquired::Primary(listener),
            // 端口确实被占用：可能是本应用的首实例，先尝试唤醒它。
            Err(bind_err) if bind_err.kind() == ErrorKind::AddrInUse => match activate(*addr) {
                Ok(()) => return Acquired::Activated,
                // 占用它的只是别的程序的一条连接（没有监听者）：这个地址当不了锁，
                // 换下一个候选地址，而不是直接放弃单实例保护。
                Err(ActivateFailure::NotListening(connect_err)) => failures.push(format!(
                    "端口 {addr} 被其他程序的连接占用且无人监听: {connect_err}"
                )),
                // 有监听者却不应答：确实存在一个僵死实例，再起一个就是双开。
                Err(ActivateFailure::Rejected(reason)) => {
                    return Acquired::Unresponsive(format!("{reason}；端口占用错误: {bind_err}"))
                }
            },
            // bind 被拒 ≠ 端口被占用。Windows 把地址划进保留/排除端口段时返回
            // WSAEACCES(10013)，本应用的任何实例都不可能在这样一个地址上监听，
            // 既不该去唤醒谁，也不该退出——换下一个候选地址。
            Err(bind_err) => failures.push(format!("端口 {addr} 无法绑定: {bind_err}")),
        }
    }
    Acquired::PrimaryWithoutLock(format!(
        "所有候选锁地址都不可用（{}）；照常启动，本轮不启用单实例保护",
        failures.join("；")
    ))
}

/// 候选锁地址：显式覆盖（若合法）优先，随后是默认端口与回退端口。
fn lock_addrs() -> Vec<SocketAddr> {
    candidates(configured_lock_addr().unwrap_or_else(default_lock_addr))
}

fn candidates(primary: SocketAddr) -> Vec<SocketAddr> {
    let mut addrs = Vec::with_capacity(FALLBACK_LOCK_PORTS.len() + 1);
    addrs.push(primary);
    for port in FALLBACK_LOCK_PORTS {
        let addr = SocketAddr::new(primary.ip(), port);
        if !addrs.contains(&addr) {
            addrs.push(addr);
        }
    }
    addrs
}

fn default_lock_addr() -> SocketAddr {
    SocketAddr::from(([127, 0, 0, 1], DEFAULT_LOCK_PORT))
}

/// `AM_LOCK_ADDR` 覆盖；值非法时退回默认端口，绝不因为一个环境变量写错而打不开。
fn configured_lock_addr() -> Option<SocketAddr> {
    let raw = std::env::var(LOCK_ADDR_ENV).ok()?;
    let raw = raw.trim();
    if raw.is_empty() {
        return None;
    }
    match raw.parse() {
        Ok(addr) => Some(addr),
        Err(e) => {
            eprintln!(
                "[SingleInstance] {LOCK_ADDR_ENV}={raw} 不是合法的套接字地址: {e}；改用默认端口"
            );
            None
        }
    }
}

/// 连接既有实例失败的两类原因：端口上根本没有监听者（别人的连接占着这个本地端口），
/// 或者有监听者但没能完成激活握手。
#[derive(Debug)]
enum ActivateFailure {
    NotListening(String),
    Rejected(String),
}

fn activate_existing_at(addr: SocketAddr) -> Result<(), ActivateFailure> {
    let mut stream = match TcpStream::connect_timeout(&addr, CONNECT_TIMEOUT) {
        Ok(stream) => stream,
        // 连接被拒说明这个端口上没有进程在 listen：占用它的只是别的程序的连接
        // （macOS 的临时端口范围覆盖 49271，普通出站连接也会用到它），不是本应用实例。
        Err(e) if e.kind() == ErrorKind::ConnectionRefused => {
            return Err(ActivateFailure::NotListening(format!(
                "无法连接既有实例: {e}"
            )))
        }
        Err(e) => return Err(ActivateFailure::Rejected(format!("无法连接既有实例: {e}"))),
    };
    let _ = stream.set_write_timeout(Some(IO_TIMEOUT));
    let _ = stream.set_read_timeout(Some(ACTIVATE_TIMEOUT));

    stream
        .write_all(ACTIVATE_REQUEST)
        .map_err(|e| ActivateFailure::Rejected(format!("发送激活请求失败: {e}")))?;
    let _ = stream.flush();

    let mut buf = [0u8; 32];
    let received = stream
        .read(&mut buf)
        .map_err(|e| ActivateFailure::Rejected(format!("等待既有实例回执失败: {e}")))?;
    if buf[..received].starts_with(ACTIVATE_ACK) {
        Ok(())
    } else {
        Err(ActivateFailure::Rejected(format!(
            "既有实例回执异常: {}",
            String::from_utf8_lossy(&buf[..received]).trim()
        )))
    }
}

/// 在首实例中常驻接受激活请求。线程失败不影响应用本体，仅失去「双击图标唤起」能力。
pub fn spawn_activation_listener(listener: TcpListener, app: tauri::AppHandle) {
    let spawned = std::thread::Builder::new()
        .name("am-instance-activate".into())
        .spawn(move || {
            for incoming in listener.incoming() {
                let Ok(stream) = incoming else { continue };
                serve_activation(stream, &app);
            }
        });
    if let Err(e) = spawned {
        eprintln!("[SingleInstance] 激活通道线程启动失败: {e}");
    }
}

fn serve_activation(mut stream: TcpStream, app: &tauri::AppHandle) {
    let _ = stream.set_read_timeout(Some(IO_TIMEOUT));
    let _ = stream.set_write_timeout(Some(IO_TIMEOUT));

    let mut buf = [0u8; 64];
    let Ok(received) = stream.read(&mut buf) else {
        return;
    };
    // 只认本应用的协议前缀：其他程序对端口的探测一律不回应，交由对方超时处理。
    if !buf[..received].starts_with(b"AM-ACTIVATE") {
        return;
    }

    let ack: &[u8] = if request_activation(app) {
        ACTIVATE_ACK
    } else {
        ACTIVATE_FAIL
    };
    let _ = stream.write_all(ack);
    let _ = stream.flush();
    let _ = stream.shutdown(Shutdown::Both);
}

/// Wait for the same serialized restore used by tray clicks.
fn request_activation(app: &tauri::AppHandle) -> bool {
    let (tx, rx) = std::sync::mpsc::channel();
    crate::tray::dispatch(app, move |handle| {
        let _ = tx.send(crate::tray::activate_main_window(handle));
    });
    rx.recv_timeout(ACTIVATE_TIMEOUT).unwrap_or(false)
}

/// 端口被占用但对端不响应：显式告诉用户发生了什么，而不是静默退出。
pub fn report_unresponsive(reason: &str) {
    let message = format!(
        "Antigravity Manager 似乎已在运行，但无法唤醒它的主窗口。\n\n{reason}\n\n\
         请在任务管理器中结束 am-gui.exe（Antigravity Manager）后重新打开。"
    );
    eprintln!("{message}");
    #[cfg(windows)]
    native_error_box(&message);
}

/// Windows 无控制台，只有原生对话框能让「打不开」变得可见。
#[cfg(windows)]
fn native_error_box(message: &str) {
    const MB_ICONERROR: u32 = 0x0000_0010;
    const MB_TOPMOST: u32 = 0x0004_0000;

    extern "system" {
        fn MessageBoxW(
            hwnd: *mut core::ffi::c_void,
            text: *const u16,
            caption: *const u16,
            u_type: u32,
        ) -> i32;
    }

    use std::os::windows::ffi::OsStrExt;
    fn wide(value: &str) -> Vec<u16> {
        std::ffi::OsStr::new(value)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect()
    }

    let text = wide(message);
    let caption = wide("Antigravity Manager");
    // SAFETY: 两个 UTF-16 缓冲区均以 NUL 结尾且在调用期间保持存活；空句柄表示无父窗口。
    unsafe {
        MessageBoxW(
            std::ptr::null_mut(),
            text.as_ptr(),
            caption.as_ptr(),
            MB_ICONERROR | MB_TOPMOST,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 用随机端口模拟一个在线首实例，返回它收到的请求字节。
    fn spawn_primary(reply: &'static [u8]) -> (SocketAddr, std::thread::JoinHandle<Vec<u8>>) {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind ephemeral port");
        let addr = listener.local_addr().expect("local addr");
        let handle = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("accept activation");
            let mut buf = [0u8; 64];
            let received = stream.read(&mut buf).unwrap_or(0);
            let request = buf[..received].to_vec();
            let _ = stream.write_all(reply);
            let _ = stream.flush();
            request
        });
        (addr, handle)
    }

    #[test]
    fn activation_request_reaches_primary_and_ack_is_accepted() {
        let (addr, primary) = spawn_primary(ACTIVATE_ACK);

        assert!(activate_existing_at(addr).is_ok());

        let request = primary.join().expect("primary thread");
        assert!(
            request.starts_with(b"AM-ACTIVATE"),
            "应使用激活协议前缀，实际: {:?}",
            String::from_utf8_lossy(&request)
        );
    }

    #[test]
    fn failed_activation_reply_is_reported_instead_of_silently_accepted() {
        let (addr, primary) = spawn_primary(ACTIVATE_FAIL);

        let err = activate_existing_at(addr).expect_err("回执为失败时不应视为已唤起");

        let ActivateFailure::Rejected(reason) = err else {
            panic!("回执失败属于握手失败，实际: {err:?}");
        };
        assert!(
            reason.contains("回执异常"),
            "错误应说明回执异常，实际: {reason}"
        );
        let _ = primary.join();
    }

    #[test]
    fn peer_that_never_answers_is_not_mistaken_for_a_wakeup() {
        // 端口被其他程序占用：对端不认协议直接断开，必须报错而不是假装已唤起。
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind ephemeral port");
        let addr = listener.local_addr().expect("local addr");
        let holder = std::thread::spawn(move || {
            let (stream, _) = listener.accept().expect("accept activation");
            drop(stream);
        });

        assert!(
            activate_existing_at(addr).is_err(),
            "对端不响应时必须报告失败"
        );
        let _ = holder.join();
    }

    /// 占一个随机空闲端口再立刻释放，得到一个「此刻空闲」的候选地址。
    fn reserve_addr() -> SocketAddr {
        let probe = TcpListener::bind("127.0.0.1:0").expect("reserve port");
        let addr = probe.local_addr().expect("local addr");
        drop(probe);
        addr
    }

    /// 抢到锁之后就不该再去唤醒任何实例。
    fn never_activate(addr: SocketAddr) -> Result<(), ActivateFailure> {
        panic!("抢到锁后不应再唤醒 {addr} 上的实例")
    }

    fn bind_real(addr: SocketAddr) -> std::io::Result<TcpListener> {
        TcpListener::bind(addr)
    }

    #[test]
    fn free_port_is_acquired_as_primary() {
        let addr = reserve_addr();

        match acquire_with(&[addr], bind_real, never_activate) {
            Acquired::Primary(_listener) => {}
            other => panic!("空闲端口应当抢占成功，实际: {}", describe(&other)),
        }
    }

    #[test]
    fn running_instance_is_activated_instead_of_starting_second() {
        let (addr, primary) = spawn_primary(ACTIVATE_ACK);

        match acquire_with(&[addr], bind_real, activate_existing_at) {
            Acquired::Activated => {}
            other => panic!("已有实例应当被唤醒，实际: {}", describe(&other)),
        }
        let _ = primary.join();
    }

    #[test]
    fn unbindable_port_falls_back_to_next_candidate() {
        // 复现 Windows 保留端口段：bind 返回 WSAEACCES(10013)，映射为 PermissionDenied。
        // 这种地址当不了锁，必须换下一个候选，而不是判定「已有实例不响应」后退出。
        let reserved = reserve_addr();
        let free = reserve_addr();

        let acquired = acquire_with(
            &[reserved, free],
            move |addr| {
                if addr == reserved {
                    Err(std::io::Error::from(ErrorKind::PermissionDenied))
                } else {
                    TcpListener::bind(addr)
                }
            },
            never_activate,
        );

        match acquired {
            Acquired::Primary(listener) => assert_eq!(listener.local_addr().unwrap(), free),
            other => panic!("不可绑定的地址应当被跳过，实际: {}", describe(&other)),
        }
    }

    #[test]
    fn all_candidates_unbindable_still_starts_without_lock() {
        let first = reserve_addr();
        let second = reserve_addr();

        let acquired = acquire_with(
            &[first, second],
            |_addr| Err(std::io::Error::from(ErrorKind::PermissionDenied)),
            never_activate,
        );

        match acquired {
            Acquired::PrimaryWithoutLock(reason) => assert!(
                reason.contains("无法绑定"),
                "错误应说明地址不可绑定，实际: {reason}"
            ),
            other => panic!("候选全不可绑定时仍应启动，实际: {}", describe(&other)),
        }
    }

    #[test]
    fn port_held_by_other_program_falls_back_instead_of_dropping_the_lock() {
        // 另一个程序的一条连接钉在候选地址上：bind 报 AddrInUse，唤醒又发现没人监听。
        // 此时应换下一个候选地址继续抢锁，而不是直接放弃单实例保护。
        let occupied = reserve_addr();
        let free = reserve_addr();

        let acquired = acquire_with(
            &[occupied, free],
            move |addr| {
                if addr == occupied {
                    Err(std::io::Error::from(ErrorKind::AddrInUse))
                } else {
                    TcpListener::bind(addr)
                }
            },
            |_addr| {
                Err(ActivateFailure::NotListening(
                    "模拟：对端没人 listen".to_string(),
                ))
            },
        );

        match acquired {
            Acquired::Primary(listener) => assert_eq!(listener.local_addr().unwrap(), free),
            other => panic!("被他人占用的地址应当被跳过，实际: {}", describe(&other)),
        }
    }

    #[test]
    fn silent_listener_on_lock_port_is_reported_as_unresponsive() {
        // 有实例占着端口却不应答（僵死）：不能再悄悄起第二个，必须报错退出。
        let addr = reserve_addr();

        let acquired = acquire_with(
            &[addr],
            |_addr| Err(std::io::Error::from(ErrorKind::AddrInUse)),
            |_addr| Err(ActivateFailure::Rejected("模拟：握手无回执".to_string())),
        );

        match acquired {
            Acquired::Unresponsive(_) => {}
            other => panic!("僵死实例应当报错，实际: {}", describe(&other)),
        }
    }

    #[test]
    fn lock_candidates_prefer_default_port_and_stay_out_of_ephemeral_range() {
        let addrs = candidates(default_lock_addr());

        assert_eq!(addrs[0], default_lock_addr(), "默认端口必须排在首位");
        assert!(addrs.len() > 1, "必须有回退候选");

        let mut ports: Vec<u16> = addrs.iter().map(SocketAddr::port).collect();
        let total = ports.len();
        ports.sort_unstable();
        ports.dedup();
        assert_eq!(ports.len(), total, "候选地址不应重复");

        for addr in &addrs[1..] {
            assert!(
                !(49_152..=65_535).contains(&addr.port()),
                "回退端口应避开可能被系统划走的动态端口范围: {addr}"
            );
        }
    }

    #[test]
    fn dead_port_is_never_taken_for_a_wakeup() {
        // 端口空闲时，connect 在 POSIX 上被拒，而在实测的 Windows 上会被防火墙这类
        // 中间层黑洞成超时。这里只约束真正重要的一条：没有实例时必须报错，
        // 绝不能因为对端不回话就假装「已唤醒」。具体归入哪一类交给系统行为。
        let addr = reserve_addr();

        match activate_existing_at(addr) {
            Err(ActivateFailure::NotListening(reason)) | Err(ActivateFailure::Rejected(reason)) => {
                assert!(!reason.is_empty())
            }
            Ok(()) => panic!("没有实例时不应拿到回执"),
        }
    }

    fn describe(acquired: &Acquired) -> String {
        match acquired {
            Acquired::Primary(_) => "Primary".to_string(),
            Acquired::Activated => "Activated".to_string(),
            Acquired::PrimaryWithoutLock(reason) => format!("PrimaryWithoutLock({reason})"),
            Acquired::Unresponsive(reason) => format!("Unresponsive({reason})"),
        }
    }
}
