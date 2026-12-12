use crate::types::{ProxyError, ProxyNode, ProxyProtocol};
use base64::Engine as _;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{watch, RwLock, Semaphore};
use tokio::time::timeout;
use tracing::{debug, warn};

/// 默认本地热切换中继端口
pub const DEFAULT_RELAY_PORT: u16 = 17890;

/// 最大并发连接数（防止本地中继被无限连接拖垮）
const MAX_CONCURRENT_CONNECTIONS: usize = 256;
/// HTTP 头部最大字节数
const MAX_HTTP_HEAD_BYTES: usize = 64 * 1024;
/// 握手阶段超时
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(15);
/// 上游 TCP 建连超时
const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
/// 双向转发空闲超时（两端均无任何流量）
const IDLE_TIMEOUT: Duration = Duration::from_secs(300);
/// 空闲检测心跳间隔
const IDLE_TICK: Duration = Duration::from_secs(10);

/// 本地固定端口代理中继服务
///
/// 同端口自动识别 HTTP/HTTPS CONNECT 与 SOCKS5 协议，
/// 支持运行时热切换上游代理节点（或切回直连），无需重启 Antigravity。
pub struct RelayServer {
    local_addr: SocketAddr,
    upstream: Arc<RwLock<Option<ProxyNode>>>,
    shutdown_tx: watch::Sender<bool>,
}

impl RelayServer {
    /// 启动本地中继服务
    pub async fn start(
        bind_addr: &str,
        initial_upstream: Option<ProxyNode>,
    ) -> Result<Self, ProxyError> {
        let listener = TcpListener::bind(bind_addr).await?;
        let local_addr = listener.local_addr()?;
        let upstream = Arc::new(RwLock::new(initial_upstream));
        let (shutdown_tx, mut shutdown_rx) = watch::channel(false);

        let upstream_clone = Arc::clone(&upstream);
        let permits = Arc::new(Semaphore::new(MAX_CONCURRENT_CONNECTIONS));
        tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = shutdown_rx.changed() => {
                        if *shutdown_rx.borrow() {
                            debug!("am-proxy relay shutting down");
                            break;
                        }
                    }
                    accept_res = listener.accept() => {
                        match accept_res {
                            Ok((stream, _peer)) => {
                                let permit = match Arc::clone(&permits).try_acquire_owned() {
                                    Ok(p) => p,
                                    Err(_) => {
                                        warn!(
                                            "relay connection dropped: {} concurrent connections in flight",
                                            MAX_CONCURRENT_CONNECTIONS
                                        );
                                        drop(stream);
                                        continue;
                                    }
                                };
                                let up = Arc::clone(&upstream_clone);
                                tokio::spawn(async move {
                                    let _permit = permit;
                                    if let Err(e) = handle_client(stream, up).await {
                                        debug!("relay client error: {}", e);
                                    }
                                });
                            }
                            Err(e) => {
                                warn!("relay accept error: {}", e);
                            }
                        }
                    }
                }
            }
        });

        Ok(Self {
            local_addr,
            upstream,
            shutdown_tx,
        })
    }

    /// 获取本地监听地址
    pub fn local_addr(&self) -> SocketAddr {
        self.local_addr
    }

    /// 获取本地 HTTP 代理 URL
    pub fn local_http_url(&self) -> String {
        format!("http://{}", self.local_addr)
    }

    /// 运行时热切换上游节点（传 `None` 切换为直连模式）
    pub async fn switch_upstream(&self, node: Option<ProxyNode>) {
        let mut guard = self.upstream.write().await;
        *guard = node;
    }

    /// 读取当前生效的上游节点
    pub async fn current_upstream(&self) -> Option<ProxyNode> {
        self.upstream.read().await.clone()
    }

    /// 停止本地中继服务
    pub fn shutdown(&self) {
        let _ = self.shutdown_tx.send(true);
    }
}

impl Drop for RelayServer {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn now_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

async fn handle_client(
    client: TcpStream,
    upstream_lock: Arc<RwLock<Option<ProxyNode>>>,
) -> Result<(), ProxyError> {
    let mut peek_buf = [0u8; 1];
    let n = timeout(HANDSHAKE_TIMEOUT, client.peek(&mut peek_buf))
        .await
        .map_err(|_| ProxyError::Protocol("Timeout waiting for client first byte".into()))??;
    if n == 0 {
        return Ok(());
    }

    let upstream = upstream_lock.read().await.clone();

    if peek_buf[0] == 0x05 {
        handle_socks5(client, upstream).await
    } else {
        handle_http(client, upstream).await
    }
}

/// 循环读取直到完整的 HTTP 头部（`\r\n\r\n`）到齐。
///
/// 返回 `(head, remainder)`：`head` 含终止空行，`remainder` 是紧随其后的正文/隧道数据字节。
async fn read_http_head<S>(stream: &mut S) -> Result<(Vec<u8>, Vec<u8>), ProxyError>
where
    S: AsyncRead + Unpin,
{
    let mut buf: Vec<u8> = Vec::with_capacity(1024);
    let mut chunk = [0u8; 4096];
    loop {
        if let Some(pos) = find_head_end(&buf) {
            let remainder = buf.split_off(pos);
            return Ok((buf, remainder));
        }
        if buf.len() >= MAX_HTTP_HEAD_BYTES {
            return Err(ProxyError::Protocol(format!(
                "HTTP head exceeded {} bytes",
                MAX_HTTP_HEAD_BYTES
            )));
        }
        let n = timeout(HANDSHAKE_TIMEOUT, stream.read(&mut chunk))
            .await
            .map_err(|_| ProxyError::Protocol("Timeout reading HTTP head".into()))??;
        if n == 0 {
            return Err(ProxyError::Protocol(
                "Connection closed before HTTP head completed".into(),
            ));
        }
        buf.extend_from_slice(&chunk[..n]);
    }
}

fn find_head_end(buf: &[u8]) -> Option<usize> {
    buf.windows(4).position(|w| w == b"\r\n\r\n").map(|p| p + 4)
}

/// 严格解析 HTTP 状态行，返回 3 位状态码。
fn parse_http_status_code(head: &[u8]) -> Result<u16, ProxyError> {
    let text = String::from_utf8_lossy(head);
    let line = text.lines().next().unwrap_or("");
    let mut parts = line.split_whitespace();
    let version = parts.next().unwrap_or("");
    if !(version == "HTTP/1.0" || version == "HTTP/1.1") {
        return Err(ProxyError::Protocol(format!(
            "Unsupported HTTP status line: {line}"
        )));
    }
    let code = parts.next().unwrap_or("");
    let parsed = code
        .parse::<u16>()
        .map_err(|_| ProxyError::Protocol(format!("Invalid HTTP status code: {line}")))?;
    if !(100..600).contains(&parsed) {
        return Err(ProxyError::Protocol(format!(
            "Invalid HTTP status code: {line}"
        )));
    }
    Ok(parsed)
}

/// 带空闲超时的双向转发：任一端均无任何流量超过 `idle` 即主动关闭。
async fn copy_bidirectional_with_idle_timeout(
    client: &mut TcpStream,
    server: &mut TcpStream,
) -> Result<(), ProxyError> {
    let (mut cr, mut cw) = client.split();
    let (mut sr, mut sw) = server.split();
    let last_activity = Arc::new(AtomicU64::new(now_millis()));

    let tick_up = Arc::clone(&last_activity);
    let up = async move {
        let mut buf = vec![0u8; 16 * 1024];
        loop {
            match cr.read(&mut buf).await {
                Ok(0) => break,
                Ok(n) => {
                    tick_up.store(now_millis(), Ordering::Relaxed);
                    if sw.write_all(&buf[..n]).await.is_err() {
                        break;
                    }
                    tick_up.store(now_millis(), Ordering::Relaxed);
                }
                Err(_) => break,
            }
        }
        let _ = sw.shutdown().await;
    };

    let last_activity_down = Arc::clone(&last_activity);
    let down = async move {
        let mut buf = vec![0u8; 16 * 1024];
        loop {
            match sr.read(&mut buf).await {
                Ok(0) => break,
                Ok(n) => {
                    last_activity_down.store(now_millis(), Ordering::Relaxed);
                    if cw.write_all(&buf[..n]).await.is_err() {
                        break;
                    }
                    last_activity_down.store(now_millis(), Ordering::Relaxed);
                }
                Err(_) => break,
            }
        }
        let _ = cw.shutdown().await;
    };

    let guard_activity = Arc::clone(&last_activity);
    let guard = async move {
        loop {
            tokio::time::sleep(IDLE_TICK).await;
            let idle_ms = now_millis().saturating_sub(guard_activity.load(Ordering::Relaxed));
            if idle_ms >= IDLE_TIMEOUT.as_millis() as u64 {
                debug!("relay tunnel closed after {} ms of inactivity", idle_ms);
                return;
            }
        }
    };

    tokio::select! {
        _ = up => {}
        _ = down => {}
        _ = guard => {}
    }
    Ok(())
}

/// 处理本地 HTTP / HTTPS CONNECT 请求
async fn handle_http(mut client: TcpStream, upstream: Option<ProxyNode>) -> Result<(), ProxyError> {
    let (head, client_remainder) = read_http_head(&mut client).await?;
    let head_text = String::from_utf8_lossy(&head);
    let first_line = head_text.lines().next().unwrap_or("");
    let parts: Vec<&str> = first_line.split_whitespace().collect();
    if parts.len() < 2 {
        return Err(ProxyError::Protocol("Malformed HTTP request line".into()));
    }

    let method = parts[0];
    let target = parts[1];

    if method.eq_ignore_ascii_case("CONNECT") {
        // HTTPS 隧道请求: CONNECT host:port HTTP/1.1
        let (host, port) = parse_host_port(target, 443)?;
        let (mut server, upstream_remainder) =
            connect_via_upstream(&host, port, upstream.as_ref()).await?;
        client
            .write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
            .await?;
        if !upstream_remainder.is_empty() {
            client.write_all(&upstream_remainder).await?;
        }
        if !client_remainder.is_empty() {
            server.write_all(&client_remainder).await?;
        }
        copy_bidirectional_with_idle_timeout(&mut client, &mut server).await?;
    } else if let Some(node) = upstream
        .as_ref()
        .filter(|n| n.protocol == ProxyProtocol::Http)
    {
        // 直接透传给上游 HTTP 代理（需要时补注入认证头）
        let mut server = tcp_connect(&node.host, node.port).await?;
        let outbound = inject_proxy_authorization(&head, node);
        server.write_all(&outbound).await?;
        if !client_remainder.is_empty() {
            server.write_all(&client_remainder).await?;
        }
        copy_bidirectional_with_idle_timeout(&mut client, &mut server).await?;
    } else {
        // 解析 URL 目标并通过 SOCKS5 或直连转发
        let parsed = url::Url::parse(target)
            .map_err(|e| ProxyError::Protocol(format!("Invalid HTTP proxy URL: {}", e)))?;
        let host = parsed
            .host_str()
            .ok_or_else(|| ProxyError::Protocol("Missing host in HTTP request".into()))?;
        let port = parsed.port_or_known_default().unwrap_or(80);
        let (mut server, upstream_remainder) =
            connect_via_upstream(host, port, upstream.as_ref()).await?;
        server.write_all(&head).await?;
        server.write_all(&client_remainder).await?;
        if !upstream_remainder.is_empty() {
            client.write_all(&upstream_remainder).await?;
        }
        copy_bidirectional_with_idle_timeout(&mut client, &mut server).await?;
    }

    Ok(())
}

/// 处理本地 SOCKS5 请求（本地侧无认证）
async fn handle_socks5(
    mut client: TcpStream,
    upstream: Option<ProxyNode>,
) -> Result<(), ProxyError> {
    let mut header = [0u8; 2];
    timeout(HANDSHAKE_TIMEOUT, client.read_exact(&mut header))
        .await
        .map_err(|_| ProxyError::Protocol("Timeout reading SOCKS5 greeting".into()))??;
    if header[0] != 0x05 {
        return Err(ProxyError::Protocol("Not a SOCKS5 greeting".into()));
    }
    let nmethods = header[1] as usize;
    if nmethods == 0 {
        return Err(ProxyError::Protocol(
            "SOCKS5 greeting without methods".into(),
        ));
    }
    let mut methods = vec![0u8; nmethods];
    timeout(HANDSHAKE_TIMEOUT, client.read_exact(&mut methods))
        .await
        .map_err(|_| ProxyError::Protocol("Timeout reading SOCKS5 methods".into()))??;

    // 回复：无需认证
    client.write_all(&[0x05, 0x00]).await?;

    // 读取 CONNECT 请求头
    let mut req = [0u8; 4];
    timeout(HANDSHAKE_TIMEOUT, client.read_exact(&mut req))
        .await
        .map_err(|_| ProxyError::Protocol("Timeout reading SOCKS5 request".into()))??;
    if req[1] != 0x01 {
        client
            .write_all(&[0x05, 0x07, 0x00, 0x01, 0, 0, 0, 0, 0, 0])
            .await?;
        return Err(ProxyError::Protocol(
            "Only SOCKS5 CONNECT is supported".into(),
        ));
    }

    let host = match req[3] {
        0x01 => {
            let mut ip = [0u8; 4];
            client.read_exact(&mut ip).await?;
            std::net::Ipv4Addr::from(ip).to_string()
        }
        0x03 => {
            let mut len = [0u8; 1];
            client.read_exact(&mut len).await?;
            let mut domain = vec![0u8; len[0] as usize];
            client.read_exact(&mut domain).await?;
            String::from_utf8_lossy(&domain).to_string()
        }
        0x04 => {
            let mut ip = [0u8; 16];
            client.read_exact(&mut ip).await?;
            std::net::Ipv6Addr::from(ip).to_string()
        }
        other => {
            return Err(ProxyError::Protocol(format!(
                "Unsupported SOCKS5 ATYP: {}",
                other
            )))
        }
    };

    let mut port_buf = [0u8; 2];
    client.read_exact(&mut port_buf).await?;
    let port = u16::from_be_bytes(port_buf);

    let (mut server, upstream_remainder) =
        match connect_via_upstream(&host, port, upstream.as_ref()).await {
            Ok(v) => v,
            Err(e) => {
                let _ = client
                    .write_all(&[0x05, 0x05, 0x00, 0x01, 0, 0, 0, 0, 0, 0])
                    .await;
                return Err(e);
            }
        };

    // 回复连接成功
    client
        .write_all(&[0x05, 0x00, 0x00, 0x01, 0, 0, 0, 0, 0, 0])
        .await?;
    if !upstream_remainder.is_empty() {
        client.write_all(&upstream_remainder).await?;
    }
    copy_bidirectional_with_idle_timeout(&mut client, &mut server).await?;
    Ok(())
}

async fn tcp_connect(host: &str, port: u16) -> Result<TcpStream, ProxyError> {
    let fut = TcpStream::connect(format!("{}:{}", host, port));
    let stream = timeout(CONNECT_TIMEOUT, fut)
        .await
        .map_err(|_| ProxyError::Protocol(format!("Timeout connecting to {}:{}", host, port)))??;
    let _ = stream.set_nodelay(true);
    Ok(stream)
}

/// 生成上游 HTTP 代理 Basic 认证头（`Proxy-Authorization`）。
fn basic_auth_value(node: &ProxyNode) -> Option<String> {
    let user = node
        .username
        .as_deref()
        .map(str::trim)
        .filter(|u| !u.is_empty())?;
    let pass = node.password.as_deref().unwrap_or("");
    let raw = format!("{}:{}", user, pass);
    let encoded = base64::engine::general_purpose::STANDARD.encode(raw.as_bytes());
    Some(format!("Basic {}", encoded))
}

fn has_proxy_authorization(head: &[u8]) -> bool {
    String::from_utf8_lossy(head).lines().any(|line| {
        line.to_ascii_lowercase()
            .starts_with("proxy-authorization:")
    })
}

/// 在上游 HTTP 代理请求中补注入 `Proxy-Authorization`（若调用方未自带）。
fn inject_proxy_authorization(head: &[u8], node: &ProxyNode) -> Vec<u8> {
    let Some(auth) = basic_auth_value(node) else {
        return head.to_vec();
    };
    if has_proxy_authorization(head) {
        return head.to_vec();
    }
    let text = String::from_utf8_lossy(head);
    if let Some(pos) = text.find("\r\n\r\n") {
        let mut out = Vec::with_capacity(head.len() + auth.len() + 32);
        out.extend_from_slice(text[..pos].as_bytes());
        out.extend_from_slice(format!("\r\nProxy-Authorization: {}\r\n\r\n", auth).as_bytes());
        out
    } else {
        head.to_vec()
    }
}

/// 通过指定上游代理（HTTP / SOCKS5）或直连建立到目标 host:port 的 TCP 隧道。
///
/// 返回 `(stream, remainder)`；`remainder` 是上游在握手响应之后已经发送的数据，
/// 调用方必须先转发给对端，否则会丢包。
async fn connect_via_upstream(
    target_host: &str,
    target_port: u16,
    upstream: Option<&ProxyNode>,
) -> Result<(TcpStream, Vec<u8>), ProxyError> {
    match upstream {
        None => Ok((tcp_connect(target_host, target_port).await?, Vec::new())),
        Some(node) => match node.protocol {
            ProxyProtocol::Http => {
                let mut stream = tcp_connect(&node.host, node.port).await?;
                let mut connect_req = format!(
                    "CONNECT {}:{} HTTP/1.1\r\nHost: {}:{}\r\n",
                    target_host, target_port, target_host, target_port
                );
                if let Some(auth) = basic_auth_value(node) {
                    connect_req.push_str(&format!("Proxy-Authorization: {}\r\n", auth));
                }
                connect_req.push_str("\r\n");
                stream.write_all(connect_req.as_bytes()).await?;
                let (head, remainder) = read_http_head(&mut stream).await?;
                let code = parse_http_status_code(&head)?;
                if code != 200 {
                    return Err(ProxyError::Protocol(format!(
                        "Upstream HTTP CONNECT failed with status {}: {}",
                        code,
                        String::from_utf8_lossy(&head).lines().next().unwrap_or("")
                    )));
                }
                Ok((stream, remainder))
            }
            ProxyProtocol::Socks5 => {
                let mut stream = tcp_connect(&node.host, node.port).await?;
                let has_auth = node
                    .username
                    .as_deref()
                    .map(str::trim)
                    .is_some_and(|u| !u.is_empty());

                if has_auth {
                    stream.write_all(&[0x05, 0x02, 0x00, 0x02]).await?;
                } else {
                    stream.write_all(&[0x05, 0x01, 0x00]).await?;
                }
                let mut resp = [0u8; 2];
                timeout(HANDSHAKE_TIMEOUT, stream.read_exact(&mut resp))
                    .await
                    .map_err(|_| {
                        ProxyError::Protocol("Timeout in SOCKS5 greeting reply".into())
                    })??;
                if resp[0] != 0x05 {
                    return Err(ProxyError::Protocol("Upstream is not SOCKS5".into()));
                }
                match resp[1] {
                    0x00 => {}
                    0x02 => {
                        // RFC 1929 用户名/密码子协商
                        let user = node.username.as_deref().map(str::trim).unwrap_or("");
                        let pass = node.password.as_deref().unwrap_or("");
                        if user.len() > 255 || pass.len() > 255 {
                            return Err(ProxyError::Protocol(
                                "SOCKS5 username/password must be at most 255 bytes".into(),
                            ));
                        }
                        let mut req = Vec::with_capacity(3 + user.len() + pass.len());
                        req.push(0x01);
                        req.push(user.len() as u8);
                        req.extend_from_slice(user.as_bytes());
                        req.push(pass.len() as u8);
                        req.extend_from_slice(pass.as_bytes());
                        stream.write_all(&req).await?;
                        let mut auth_resp = [0u8; 2];
                        timeout(HANDSHAKE_TIMEOUT, stream.read_exact(&mut auth_resp))
                            .await
                            .map_err(|_| {
                                ProxyError::Protocol("Timeout in SOCKS5 auth reply".into())
                            })??;
                        if auth_resp[1] != 0x00 {
                            return Err(ProxyError::Protocol(format!(
                                "Upstream SOCKS5 username/password rejected, status={}",
                                auth_resp[1]
                            )));
                        }
                    }
                    0xFF => {
                        return Err(ProxyError::Protocol(
                            "Upstream SOCKS5 rejected all offered auth methods".into(),
                        ))
                    }
                    other => {
                        return Err(ProxyError::Protocol(format!(
                            "Upstream SOCKS5 selected unsupported auth method 0x{:02x}",
                            other
                        )))
                    }
                }

                // CONNECT 请求（域名模式 0x03）
                let host_bytes = target_host.as_bytes();
                if host_bytes.len() > 255 {
                    return Err(ProxyError::Protocol("Target hostname too long".into()));
                }
                let mut req = Vec::with_capacity(7 + host_bytes.len());
                req.extend_from_slice(&[0x05, 0x01, 0x00, 0x03, host_bytes.len() as u8]);
                req.extend_from_slice(host_bytes);
                req.extend_from_slice(&target_port.to_be_bytes());
                stream.write_all(&req).await?;

                let mut head = [0u8; 4];
                timeout(HANDSHAKE_TIMEOUT, stream.read_exact(&mut head))
                    .await
                    .map_err(|_| {
                        ProxyError::Protocol("Timeout in SOCKS5 connect reply".into())
                    })??;
                if head[1] != 0x00 {
                    return Err(ProxyError::Protocol(format!(
                        "Upstream SOCKS5 connect failed, code={}",
                        head[1]
                    )));
                }
                // 消耗剩余绑定地址字节
                match head[3] {
                    0x01 => {
                        let mut skip = [0u8; 6];
                        stream.read_exact(&mut skip).await?;
                    }
                    0x03 => {
                        let mut len = [0u8; 1];
                        stream.read_exact(&mut len).await?;
                        let mut skip = vec![0u8; len[0] as usize + 2];
                        stream.read_exact(&mut skip).await?;
                    }
                    0x04 => {
                        let mut skip = [0u8; 18];
                        stream.read_exact(&mut skip).await?;
                    }
                    _ => {}
                }
                Ok((stream, Vec::new()))
            }
        },
    }
}

fn parse_host_port(raw: &str, default_port: u16) -> Result<(String, u16), ProxyError> {
    if let Some((h, p)) = raw.rsplit_once(':') {
        let port = p
            .parse::<u16>()
            .map_err(|_| ProxyError::Protocol(format!("Invalid port in {}", raw)))?;
        Ok((h.trim_matches(['[', ']']).to_string(), port))
    } else {
        Ok((raw.to_string(), default_port))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::{ProxyProtocol, ProxySource};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    fn node(
        protocol: ProxyProtocol,
        host: String,
        port: u16,
        user: Option<&str>,
        pass: Option<&str>,
    ) -> ProxyNode {
        ProxyNode {
            name: "test".into(),
            host,
            port,
            protocol,
            username: user.map(|s| s.to_string()),
            password: pass.map(|s| s.to_string()),
            latency_ms: None,
            source: ProxySource::Custom,
        }
    }

    #[tokio::test]
    async fn http_connect_handles_fragmented_headers() {
        // mock 上游：分片回 200，随后回显数据
        let upstream_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let up_addr = upstream_listener.local_addr().unwrap();
        tokio::spawn(async move {
            let (mut sock, _) = upstream_listener.accept().await.unwrap();
            let mut buf = [0u8; 1024];
            let _ = sock.read(&mut buf).await.unwrap();
            sock.write_all(b"HTTP/1.1 200").await.unwrap();
            tokio::time::sleep(Duration::from_millis(20)).await;
            sock.write_all(b" Connection Established\r\n\r\n")
                .await
                .unwrap();
            let mut echo = [0u8; 64];
            if let Ok(n) = sock.read(&mut echo).await {
                let _ = sock.write_all(&echo[..n]).await;
            }
        });

        let relay = RelayServer::start(
            "127.0.0.1:0",
            Some(node(
                ProxyProtocol::Http,
                "127.0.0.1".into(),
                up_addr.port(),
                None,
                None,
            )),
        )
        .await
        .unwrap();

        let mut client = TcpStream::connect(relay.local_addr()).await.unwrap();
        // 分片发送 CONNECT 头
        client
            .write_all(b"CONNECT example.com:443 HTT")
            .await
            .unwrap();
        tokio::time::sleep(Duration::from_millis(30)).await;
        client
            .write_all(b"P/1.1\r\nHost: example.com:443\r\n\r\n")
            .await
            .unwrap();

        let (head, rest) = read_http_head(&mut client).await.unwrap();
        assert_eq!(parse_http_status_code(&head).unwrap(), 200);
        assert!(rest.is_empty());

        client.write_all(b"ping").await.unwrap();
        let mut echo = [0u8; 16];
        let n = timeout(Duration::from_secs(3), client.read(&mut echo))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(&echo[..n], b"ping");
    }

    #[tokio::test]
    async fn upstream_http_proxy_sends_basic_auth() {
        let upstream_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let up_addr = upstream_listener.local_addr().unwrap();
        let (tx, rx) = tokio::sync::oneshot::channel::<String>();
        tokio::spawn(async move {
            let (mut sock, _) = upstream_listener.accept().await.unwrap();
            let (head, _) = read_http_head(&mut sock).await.unwrap();
            let _ = tx.send(String::from_utf8_lossy(&head).to_string());
            sock.write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
                .await
                .unwrap();
            tokio::time::sleep(Duration::from_millis(200)).await;
        });

        let _ = connect_via_upstream(
            "example.com",
            443,
            Some(&node(
                ProxyProtocol::Http,
                "127.0.0.1".into(),
                up_addr.port(),
                Some("alice"),
                Some("s3cret"),
            )),
        )
        .await
        .unwrap();

        let head = rx.await.unwrap();
        let expected = base64::engine::general_purpose::STANDARD.encode("alice:s3cret".as_bytes());
        assert!(
            head.contains(&format!("Proxy-Authorization: Basic {}", expected)),
            "实际头部: {head}"
        );
    }

    #[tokio::test]
    async fn upstream_socks5_proxy_supports_rfc1929_auth() {
        let upstream_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let up_addr = upstream_listener.local_addr().unwrap();
        let (tx, rx) = tokio::sync::oneshot::channel::<(String, String)>();
        tokio::spawn(async move {
            let (mut sock, _) = upstream_listener.accept().await.unwrap();
            let mut greeting = [0u8; 2];
            sock.read_exact(&mut greeting).await.unwrap();
            assert_eq!(greeting[0], 0x05);
            let mut methods = vec![0u8; greeting[1] as usize];
            sock.read_exact(&mut methods).await.unwrap();
            assert!(methods.contains(&0x02), "客户端必须提供用户名密码方法");
            sock.write_all(&[0x05, 0x02]).await.unwrap();

            let mut ver = [0u8; 1];
            sock.read_exact(&mut ver).await.unwrap();
            assert_eq!(ver[0], 0x01);
            let mut ulen = [0u8; 1];
            sock.read_exact(&mut ulen).await.unwrap();
            let mut user = vec![0u8; ulen[0] as usize];
            sock.read_exact(&mut user).await.unwrap();
            let mut plen = [0u8; 1];
            sock.read_exact(&mut plen).await.unwrap();
            let mut pass = vec![0u8; plen[0] as usize];
            sock.read_exact(&mut pass).await.unwrap();
            let _ = tx.send((
                String::from_utf8_lossy(&user).to_string(),
                String::from_utf8_lossy(&pass).to_string(),
            ));
            sock.write_all(&[0x01, 0x00]).await.unwrap();

            // 读取 CONNECT 请求
            let mut req = [0u8; 4];
            sock.read_exact(&mut req).await.unwrap();
            let mut len = [0u8; 1];
            sock.read_exact(&mut len).await.unwrap();
            let mut host = vec![0u8; len[0] as usize];
            sock.read_exact(&mut host).await.unwrap();
            let mut port = [0u8; 2];
            sock.read_exact(&mut port).await.unwrap();
            sock.write_all(&[0x05, 0x00, 0x00, 0x01, 127, 0, 0, 1, 0x1f, 0x90])
                .await
                .unwrap();
            tokio::time::sleep(Duration::from_millis(200)).await;
        });

        let _ = connect_via_upstream(
            "example.com",
            443,
            Some(&node(
                ProxyProtocol::Socks5,
                "127.0.0.1".into(),
                up_addr.port(),
                Some("bob"),
                Some("p@ss"),
            )),
        )
        .await
        .unwrap();

        let (user, pass) = rx.await.unwrap();
        assert_eq!(user, "bob");
        assert_eq!(pass, "p@ss");
    }
}
