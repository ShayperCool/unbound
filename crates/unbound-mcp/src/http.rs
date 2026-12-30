use crate::{protocol::Router as McpRouter, state::SharedState};
use anyhow::{Context, Result, bail};
use axum::{
    Router,
    extract::{Request, State},
    http::{HeaderMap, HeaderName, HeaderValue, StatusCode, Version, header},
    middleware::{self, Next},
    response::{
        IntoResponse, Response,
        sse::{Event, Sse},
    },
    routing::{get, post},
};
use futures_core::Stream;
use serde_json::json;
use std::{
    collections::HashSet,
    convert::Infallible,
    fs::{self, OpenOptions},
    io::Write as _,
    net::{SocketAddr, TcpListener},
    path::Path,
    pin::Pin,
    sync::{Arc, Mutex},
    task::{Context as TaskContext, Poll},
    time::Duration,
};
use tokio::sync::{mpsc, watch};

pub const MCP_SESSION_ID_HEADER: &str = "mcp-session-id";
const AUTH_TOKEN_BYTES: usize = 32;
const SESSION_ID_BYTES: usize = 16;

#[derive(Clone)]
struct HttpState {
    shared: Arc<SharedState>,
    router: Arc<McpRouter>,
    http_url: String,
    bound_addr: SocketAddr,
    auth_token: Arc<str>,
    sessions: Arc<SessionTracker>,
    shutdown_rx: watch::Receiver<bool>,
}

struct SessionTracker {
    active: Mutex<HashSet<String>>,
    closed: Mutex<HashSet<String>>,
}

impl SessionTracker {
    fn new() -> Self {
        Self {
            active: Mutex::new(HashSet::new()),
            closed: Mutex::new(HashSet::new()),
        }
    }

    fn resolve_or_create(&self, requested: Option<&str>) -> std::result::Result<String, ()> {
        if let Some(id) = requested.map(str::trim).filter(|s| !s.is_empty()) {
            let closed = self.closed.lock().unwrap_or_else(|e| e.into_inner());
            if closed.contains(id) {
                return Err(());
            }
            drop(closed);
            self.active
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(id.to_string());
            return Ok(id.to_string());
        }

        let random_hex = generate_random_hex(SESSION_ID_BYTES).map_err(|_| ())?;
        let id = format!("unbound-{random_hex}");
        self.active
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(id.clone());
        Ok(id)
    }

    fn close(&self, session_id: &str) {
        let trimmed = session_id.trim();
        if trimmed.is_empty() {
            return;
        }
        self.active
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(trimmed);
        self.closed
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(trimmed.to_string());
    }
}

/// Fills `buf` with cryptographically strong random bytes from the operating system CSPRNG.
#[cfg(unix)]
fn fill_os_random(buf: &mut [u8]) -> Result<()> {
    use std::io::Read as _;
    let mut file = fs::File::open("/dev/urandom")
        .context("failed to open /dev/urandom for MCP HTTP CSPRNG")?;
    file.read_exact(buf)
        .context("failed to read random bytes from /dev/urandom")?;
    Ok(())
}

/// Fills `buf` with cryptographically strong random bytes from the Windows system CSPRNG.
#[cfg(windows)]
fn fill_os_random(buf: &mut [u8]) -> Result<()> {
    const BCRYPT_USE_SYSTEM_PREFERRED_RNG: u32 = 0x0000_0002;
    #[link(name = "bcrypt")]
    unsafe extern "system" {
        fn BCryptGenRandom(
            h_algorithm: *mut std::ffi::c_void,
            pb_buffer: *mut u8,
            cb_buffer: u32,
            dw_flags: u32,
        ) -> i32;
    }
    let len = u32::try_from(buf.len()).context("random buffer too large")?;
    let status = unsafe {
        BCryptGenRandom(
            std::ptr::null_mut(),
            buf.as_mut_ptr(),
            len,
            BCRYPT_USE_SYSTEM_PREFERRED_RNG,
        )
    };
    if status < 0 {
        bail!(
            "BCryptGenRandom failed with NTSTATUS 0x{:08x}",
            status as u32
        );
    }
    Ok(())
}

fn generate_random_hex(num_bytes: usize) -> Result<String> {
    let mut bytes = vec![0u8; num_bytes];
    fill_os_random(&mut bytes)?;
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(num_bytes * 2);
    for b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    Ok(out)
}

/// Generates a cryptographically random 256-bit Bearer auth token encoded as 64 lowercase hex chars.
pub fn generate_auth_token() -> Result<String> {
    generate_random_hex(AUTH_TOKEN_BYTES)
}

fn validate_configured_token(token: &str) -> Result<String> {
    if token.is_empty() {
        bail!("MCP HTTP auth token must not be empty");
    }
    if !token.bytes().all(|b| b.is_ascii_graphic()) {
        bail!("MCP HTTP auth token must contain only printable non-whitespace ASCII characters");
    }
    Ok(token.to_string())
}

/// Constant-time byte slice equality check for Bearer token verification.
///
/// Always iterates across every byte of `expected` without short-circuiting on
/// mismatch and folds length differences into the accumulator.
fn constant_time_eq(expected: &[u8], provided: &[u8]) -> bool {
    let len_diff = expected.len() ^ provided.len();
    let mut byte_diff = 0u8;
    for (i, &eb) in expected.iter().enumerate() {
        let pb = provided.get(i).copied().unwrap_or(0);
        byte_diff |= eb ^ pb;
    }
    std::hint::black_box(len_diff | usize::from(byte_diff)) == 0
}

fn is_allowed_loopback_hostname(hostname: &str, bound_addr: SocketAddr) -> bool {
    if hostname.eq_ignore_ascii_case("localhost") || hostname == "127.0.0.1" || hostname == "[::1]"
    {
        return true;
    }
    match bound_addr.ip() {
        std::net::IpAddr::V4(ip) => ip.is_loopback() && hostname == ip.to_string(),
        std::net::IpAddr::V6(ip) => ip.is_loopback() && hostname == format!("[{ip}]"),
    }
}

/// Accepts only loopback host authorities matching `bound_addr.port()`:
/// `127.0.0.1:<port>`, `localhost:<port>` (case-insensitive), `[::1]:<port>`,
/// or the exact bound loopback IP (omitting `:<port>` only when `port == 80`).
fn is_allowed_loopback_host(host: &str, bound_addr: SocketAddr) -> bool {
    let bound_port = bound_addr.port();
    if host.is_empty() || host.trim() != host {
        return false;
    }
    if bound_port == 80 && is_allowed_loopback_hostname(host, bound_addr) {
        return true;
    }
    let Some((hostname, port_str)) = host.rsplit_once(':') else {
        return false;
    };
    if port_str.is_empty()
        || !port_str.bytes().all(|b| b.is_ascii_digit())
        || (port_str.len() > 1 && port_str.starts_with('0'))
    {
        return false;
    }
    let Ok(port) = port_str.parse::<u16>() else {
        return false;
    };
    if port != bound_port {
        return false;
    }
    is_allowed_loopback_hostname(hostname, bound_addr)
}

/// Accepts only exact loopback HTTP origins matching `bound_addr`:
/// `http://127.0.0.1:<port>`, `http://localhost:<port>`, `http://[::1]:<port>`,
/// or `http://<bound-loopback-ip>:<port>`.
fn is_allowed_loopback_origin(origin: &str, bound_addr: SocketAddr) -> bool {
    const HTTP_SCHEME: &str = "http://";
    if origin.len() <= HTTP_SCHEME.len()
        || !origin.as_bytes()[..HTTP_SCHEME.len()].eq_ignore_ascii_case(HTTP_SCHEME.as_bytes())
    {
        return false;
    }
    is_allowed_loopback_host(&origin[HTTP_SCHEME.len()..], bound_addr)
}

fn validate_request_host(request: &Request, bound_addr: SocketAddr) -> bool {
    let mut iter = request.headers().get_all(header::HOST).iter();
    if let Some(first) = iter.next() {
        if iter.next().is_some() {
            return false;
        }
        let Ok(host_str) = first.to_str() else {
            return false;
        };
        return is_allowed_loopback_host(host_str, bound_addr);
    }
    // HTTP/2 carries the host authority in `:authority` (exposed via URI authority).
    if request.version() == Version::HTTP_2
        && let Some(authority) = request.uri().authority()
    {
        return is_allowed_loopback_host(authority.as_str(), bound_addr);
    }
    false
}

fn validate_origin_headers(headers: &HeaderMap, bound_addr: SocketAddr) -> bool {
    let mut iter = headers.get_all(header::ORIGIN).iter();
    let Some(first) = iter.next() else {
        // Non-browser CLI/MCP clients omit Origin; Bearer authentication still applies.
        return true;
    };
    if iter.next().is_some() {
        return false;
    }
    let Ok(origin_str) = first.to_str() else {
        return false;
    };
    is_allowed_loopback_origin(origin_str, bound_addr)
}

fn validate_bearer_auth(headers: &HeaderMap, expected_token: &str) -> bool {
    let mut iter = headers.get_all(header::AUTHORIZATION).iter();
    let Some(first) = iter.next() else {
        return false;
    };
    if iter.next().is_some() {
        return false;
    }
    let Ok(auth_str) = first.to_str() else {
        return false;
    };
    let Some((scheme, token)) = auth_str.split_once(' ') else {
        return false;
    };
    if !scheme.eq_ignore_ascii_case("bearer") || token.is_empty() {
        return false;
    }
    constant_time_eq(expected_token.as_bytes(), token.as_bytes())
}

fn forbidden_response(message: &str) -> Response {
    (
        StatusCode::FORBIDDEN,
        [(header::CONTENT_TYPE, "application/json")],
        json!({
            "error": "forbidden",
            "message": message,
        })
        .to_string(),
    )
        .into_response()
}

fn unauthorized_response() -> Response {
    (
        StatusCode::UNAUTHORIZED,
        [
            (header::CONTENT_TYPE, "application/json"),
            (header::WWW_AUTHENTICATE, r#"Bearer realm="unbound-mcp""#),
        ],
        json!({
            "error": "unauthorized",
            "message": "Missing or invalid Bearer authentication token",
        })
        .to_string(),
    )
        .into_response()
}

async fn security_middleware(
    State(state): State<HttpState>,
    request: Request,
    next: Next,
) -> Response {
    if !validate_request_host(&request, state.bound_addr) {
        return forbidden_response("Forbidden: invalid Host header");
    }

    let headers = request.headers();
    if !validate_origin_headers(headers, state.bound_addr) {
        return forbidden_response("Forbidden: invalid Origin header");
    }

    if !validate_bearer_auth(headers, &state.auth_token) {
        return unauthorized_response();
    }

    next.run(request).await
}

/// Writes the local MCP HTTP session discovery metadata (`pid`, `httpUrl`, `authToken`)
/// atomically with owner-only (`0700` dir / `0600` file on Unix) permissions.
pub fn write_session_file(path: &Path, http_url: &str, auth_token: &str) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).with_context(|| {
            format!(
                "failed to create MCP HTTP session directory {}",
                parent.display()
            )
        })?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let _ = fs::set_permissions(parent, fs::Permissions::from_mode(0o700));
        }
    }

    let payload = format!(
        "{}\n",
        serde_json::to_string_pretty(&json!({
            "pid": std::process::id(),
            "httpUrl": http_url,
            "authToken": auth_token,
        }))?
    );

    let nonce = generate_random_hex(8)?;
    let tmp_name = format!(
        ".{}.tmp.{}.{nonce}",
        path.file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("mcp-http.json"),
        std::process::id()
    );
    let tmp_path = match path.parent() {
        Some(parent) => parent.join(tmp_name),
        None => Path::new(&tmp_name).to_path_buf(),
    };

    let mut open_opts = OpenOptions::new();
    open_opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        open_opts.mode(0o600);
    }

    let write_res: Result<()> = (|| {
        let mut file = open_opts.open(&tmp_path).with_context(|| {
            format!(
                "failed to create temporary MCP HTTP session file {}",
                tmp_path.display()
            )
        })?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            file.set_permissions(fs::Permissions::from_mode(0o600))
                .with_context(|| {
                    format!(
                        "failed to set 0600 permissions on MCP HTTP session file {}",
                        tmp_path.display()
                    )
                })?;
        }
        file.write_all(payload.as_bytes()).with_context(|| {
            format!(
                "failed to write MCP HTTP session file {}",
                tmp_path.display()
            )
        })?;
        file.flush()?;
        drop(file);
        fs::rename(&tmp_path, path).with_context(|| {
            format!(
                "failed to move MCP HTTP session file into {}",
                path.display()
            )
        })?;
        Ok(())
    })();

    if write_res.is_err() {
        let _ = fs::remove_file(&tmp_path);
    }
    write_res
}

/// Removes a session discovery file only if it still belongs to this process, URL, and token.
pub fn remove_session_file_if_owned(path: &Path, expected_url: &str, expected_token: &str) {
    let Ok(raw) = fs::read_to_string(path) else {
        return;
    };
    let Ok(val) = serde_json::from_str::<serde_json::Value>(&raw) else {
        return;
    };
    let pid_matches =
        val.get("pid").and_then(|v| v.as_u64()) == Some(u64::from(std::process::id()));
    let url_matches = val.get("httpUrl").and_then(|v| v.as_str()) == Some(expected_url);
    let token_matches = val
        .get("authToken")
        .and_then(|v| v.as_str())
        .is_some_and(|tok| constant_time_eq(expected_token.as_bytes(), tok.as_bytes()));
    if pid_matches && url_matches && token_matches {
        let _ = fs::remove_file(path);
    }
}

pub struct HttpServer {
    addr: SocketAddr,
    http_url: String,
    auth_token: Arc<str>,
    shutdown_tx: Option<watch::Sender<bool>>,
    runtime: Option<tokio::runtime::Runtime>,
}

impl HttpServer {
    /// Binds `addr` synchronously (supporting ephemeral ports like `127.0.0.1:0`)
    /// and starts the Streamable HTTP MCP server on a background Tokio runtime
    /// with a freshly generated cryptographically random per-session Bearer token.
    pub fn start(
        addr: SocketAddr,
        shared: Arc<SharedState>,
        mcp_router: Arc<McpRouter>,
    ) -> Result<Self> {
        Self::start_with_auth(addr, shared, mcp_router, None)
    }

    /// Binds `addr` synchronously and starts the Streamable HTTP MCP server using either
    /// an explicit Bearer token or a freshly generated 256-bit CSPRNG token when `None`.
    pub fn start_with_auth(
        addr: SocketAddr,
        shared: Arc<SharedState>,
        mcp_router: Arc<McpRouter>,
        auth_token: Option<String>,
    ) -> Result<Self> {
        if !addr.ip().is_loopback() {
            bail!(
                "MCP HTTP server only binds loopback addresses (127.0.0.1, ::1, etc.); refusing non-loopback address {addr}"
            );
        }

        let token_str = match auth_token {
            Some(tok) => validate_configured_token(&tok)?,
            None => generate_auth_token()?,
        };
        let auth_token: Arc<str> = Arc::from(token_str);

        let std_listener = TcpListener::bind(addr)
            .with_context(|| format!("failed to bind MCP HTTP listener on {addr}"))?;
        std_listener
            .set_nonblocking(true)
            .context("failed to set MCP HTTP listener non-blocking")?;
        let bound_addr = std_listener
            .local_addr()
            .context("failed to read bound MCP HTTP socket address")?;
        let http_url = format!("http://{bound_addr}/mcp");

        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("unbound-mcp-http")
            .enable_all()
            .build()
            .context("failed to create MCP HTTP Tokio runtime")?;

        let (shutdown_tx, shutdown_rx) = watch::channel(false);
        let state = HttpState {
            shared,
            router: mcp_router,
            http_url: http_url.clone(),
            bound_addr,
            auth_token: Arc::clone(&auth_token),
            sessions: Arc::new(SessionTracker::new()),
            shutdown_rx: shutdown_rx.clone(),
        };

        let app = Router::new()
            .route("/", post(post_mcp))
            .route("/mcp", post(post_mcp).get(get_mcp).delete(delete_mcp))
            .route("/health", get(get_health))
            .layer(middleware::from_fn_with_state(
                state.clone(),
                security_middleware,
            ))
            .with_state(state);

        let tokio_listener = runtime
            .block_on(async { tokio::net::TcpListener::from_std(std_listener) })
            .context("failed to adopt MCP HTTP TcpListener into Tokio")?;

        runtime.spawn(async move {
            let mut rx = shutdown_rx;
            let graceful = async move {
                while !*rx.borrow() {
                    if rx.changed().await.is_err() {
                        break;
                    }
                }
            };
            if let Err(err) = axum::serve(tokio_listener, app)
                .with_graceful_shutdown(graceful)
                .await
            {
                tracing::warn!("MCP HTTP server exited with error: {err}");
            }
        });

        Ok(Self {
            addr: bound_addr,
            http_url,
            auth_token,
            shutdown_tx: Some(shutdown_tx),
            runtime: Some(runtime),
        })
    }

    pub fn addr(&self) -> SocketAddr {
        self.addr
    }

    pub fn http_url(&self) -> &str {
        &self.http_url
    }

    pub fn auth_token(&self) -> &str {
        &self.auth_token
    }

    pub fn shutdown(&mut self) {
        if let Some(tx) = self.shutdown_tx.take() {
            let _ = tx.send(true);
        }
        if let Some(rt) = self.runtime.take() {
            rt.shutdown_timeout(Duration::from_secs(2));
        }
    }
}

impl Drop for HttpServer {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn session_header_value(headers: &HeaderMap) -> Option<&str> {
    headers
        .get(MCP_SESSION_ID_HEADER)
        .and_then(|v| v.to_str().ok())
}

fn attach_session_header(response: &mut Response, session_id: &str) {
    if let Ok(val) = HeaderValue::from_str(session_id) {
        response
            .headers_mut()
            .insert(HeaderName::from_static(MCP_SESSION_ID_HEADER), val);
    }
}

async fn post_mcp(State(state): State<HttpState>, headers: HeaderMap, body: String) -> Response {
    let session_id = match state
        .sessions
        .resolve_or_create(session_header_value(&headers))
    {
        Ok(id) => id,
        Err(()) => return StatusCode::NOT_FOUND.into_response(),
    };

    let router = Arc::clone(&state.router);
    let sid_for_dispatch = session_id.clone();
    let result = tokio::task::spawn_blocking(move || {
        router.handle_message_for_session(&sid_for_dispatch, &body)
    })
    .await;

    let mut response = match result {
        Ok(Some(json_body)) => (
            StatusCode::OK,
            [(header::CONTENT_TYPE, "application/json")],
            json_body,
        )
            .into_response(),
        Ok(None) => StatusCode::ACCEPTED.into_response(),
        Err(err) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            [(header::CONTENT_TYPE, "application/json")],
            json!({
                "jsonrpc": "2.0",
                "id": null,
                "error": {
                    "code": -32603,
                    "message": format!("Internal dispatch error: {err}")
                }
            })
            .to_string(),
        )
            .into_response(),
    };

    attach_session_header(&mut response, &session_id);
    response
}

struct ChannelSseStream(mpsc::Receiver<Event>);

impl Stream for ChannelSseStream {
    type Item = Result<Event, Infallible>;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut TaskContext<'_>) -> Poll<Option<Self::Item>> {
        match self.0.poll_recv(cx) {
            Poll::Ready(Some(event)) => Poll::Ready(Some(Ok(event))),
            Poll::Ready(None) => Poll::Ready(None),
            Poll::Pending => Poll::Pending,
        }
    }
}

async fn get_mcp(State(state): State<HttpState>, headers: HeaderMap) -> Response {
    let session_id = match state
        .sessions
        .resolve_or_create(session_header_value(&headers))
    {
        Ok(id) => id,
        Err(()) => return StatusCode::NOT_FOUND.into_response(),
    };

    let (tx, rx) = mpsc::channel(4);
    let mut shutdown_rx = state.shutdown_rx.clone();
    tokio::spawn(async move {
        if tx
            .send(Event::default().comment("connected"))
            .await
            .is_err()
        {
            return;
        }
        let mut interval = tokio::time::interval(Duration::from_secs(15));
        interval.tick().await;
        loop {
            tokio::select! {
                _ = interval.tick() => {
                    if tx.send(Event::default().comment("keep-alive")).await.is_err() {
                        break;
                    }
                }
                changed = shutdown_rx.changed() => {
                    if changed.is_err() || *shutdown_rx.borrow() {
                        break;
                    }
                }
            }
        }
    });

    let mut response = Sse::new(ChannelSseStream(rx)).into_response();
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    attach_session_header(&mut response, &session_id);
    response
}

async fn delete_mcp(State(state): State<HttpState>, headers: HeaderMap) -> Response {
    if let Some(id) = session_header_value(&headers) {
        state.sessions.close(id);
        state.router.close_session(id.trim());
    }
    (
        StatusCode::OK,
        [(header::CONTENT_TYPE, "application/json")],
        json!({ "ok": true }).to_string(),
    )
        .into_response()
}

async fn get_health(State(state): State<HttpState>) -> Response {
    let body = json!({
        "ok": true,
        "phase": state.shared.phase().as_str(),
        "httpUrl": state.http_url,
    })
    .to_string();
    (
        StatusCode::OK,
        [(header::CONTENT_TYPE, "application/json")],
        body,
    )
        .into_response()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::SessionPhase;
    use serde_json::Value;
    use std::{
        io::{Read, Write},
        net::{Ipv4Addr, TcpStream},
        sync::mpsc as std_mpsc,
    };

    fn http_request_raw(
        addr: SocketAddr,
        method: &str,
        path: &str,
        host: Option<&str>,
        extra_headers: &[(&str, &str)],
        body: &str,
    ) -> (u16, String, String) {
        let mut stream = TcpStream::connect(addr).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut req = format!("{method} {path} HTTP/1.1\r\n");
        if let Some(h) = host {
            req.push_str(&format!("Host: {h}\r\n"));
        }
        req.push_str(&format!(
            "Connection: close\r\nContent-Length: {}\r\n",
            body.len()
        ));
        for (k, v) in extra_headers {
            req.push_str(&format!("{k}: {v}\r\n"));
        }
        req.push_str("\r\n");
        req.push_str(body);
        stream.write_all(req.as_bytes()).unwrap();

        let mut resp = String::new();
        stream.read_to_string(&mut resp).unwrap();
        let (head, resp_body) = resp.split_once("\r\n\r\n").unwrap();
        let status = head
            .lines()
            .next()
            .unwrap()
            .split_whitespace()
            .nth(1)
            .unwrap()
            .parse::<u16>()
            .unwrap();
        (status, head.to_string(), resp_body.to_string())
    }

    fn http_request_authed(
        addr: SocketAddr,
        token: &str,
        method: &str,
        path: &str,
        extra_headers: &[(&str, &str)],
        body: &str,
    ) -> (u16, String, String) {
        let host = format!("127.0.0.1:{}", addr.port());
        let auth = format!("Bearer {token}");
        let mut headers = Vec::with_capacity(extra_headers.len() + 1);
        headers.push(("Authorization", auth.as_str()));
        headers.extend_from_slice(extra_headers);
        http_request_raw(addr, method, path, Some(&host), &headers, body)
    }

    fn extract_header(headers: &str, name: &str) -> Option<String> {
        for line in headers.lines().skip(1) {
            if let Some((k, v)) = line.split_once(':')
                && k.trim().eq_ignore_ascii_case(name)
            {
                return Some(v.trim().to_string());
            }
        }
        None
    }

    #[test]
    fn http_server_handles_health_rpc_batch_notifications_sse_and_delete() {
        let shared = Arc::new(SharedState::new());
        shared.set_phase(SessionPhase::Edit);
        let (tx, _rx) = std_mpsc::channel();
        let router = Arc::new(McpRouter::new(Arc::clone(&shared), tx));

        let mut server = HttpServer::start(
            SocketAddr::from((Ipv4Addr::LOCALHOST, 0)),
            shared,
            Arc::clone(&router),
        )
        .unwrap();
        let addr = server.addr();
        let token = server.auth_token().to_string();
        assert_ne!(addr.port(), 0);
        assert_eq!(token.len(), AUTH_TOKEN_BYTES * 2);
        assert!(
            token
                .bytes()
                .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        );

        // GET /health with valid Bearer token
        let (status, _, body) = http_request_authed(addr, &token, "GET", "/health", &[], "");
        assert_eq!(status, 200);
        let health: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(health["ok"], true);
        assert_eq!(health["phase"], "edit");
        assert_eq!(health["httpUrl"], server.http_url());

        // POST /mcp initialize
        let (status, headers, body) = http_request_authed(
            addr,
            &token,
            "POST",
            "/mcp",
            &[("Content-Type", "application/json")],
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-03-26"}}"#,
        );
        assert_eq!(status, 200);
        let session_id = extract_header(&headers, MCP_SESSION_ID_HEADER).unwrap();
        let init_val: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(init_val["result"]["serverInfo"]["name"], "unbound-edit");
        assert!(router.has_initialize_request());
        assert!(!router.is_initialized());

        // POST / notification (no `id`) -> 202 Accepted AND transitions router initialized state
        let (status, _, body) = http_request_authed(
            addr,
            &token,
            "POST",
            "/",
            &[
                ("Content-Type", "application/json"),
                ("Mcp-Session-Id", &session_id),
            ],
            r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
        );
        assert_eq!(status, 202);
        assert!(body.is_empty());
        assert!(
            router.is_initialized(),
            "HTTP notifications/initialized without id must mark router initialized"
        );

        // POST /mcp batch
        let (status, _, body) = http_request_authed(
            addr,
            &token,
            "POST",
            "/mcp",
            &[
                ("Content-Type", "application/json"),
                ("Mcp-Session-Id", &session_id),
            ],
            r#"[{"jsonrpc":"2.0","id":2,"method":"ping"},{"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":2}}]"#,
        );
        assert_eq!(status, 200);
        let batch: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(batch.as_array().unwrap().len(), 1);
        assert_eq!(batch[0]["id"], 2);
        assert_eq!(router.cancelled_notification_count(), 1);

        // GET /mcp SSE initial event
        {
            let mut stream = TcpStream::connect(addr).unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(3)))
                .unwrap();
            let req = format!(
                "GET /mcp HTTP/1.1\r\nHost: localhost:{}\r\nAuthorization: Bearer {token}\r\nAccept: text/event-stream\r\nMcp-Session-Id: {session_id}\r\n\r\n",
                addr.port()
            );
            stream.write_all(req.as_bytes()).unwrap();
            let mut buf = [0u8; 512];
            let n = stream.read(&mut buf).unwrap();
            let chunk = String::from_utf8_lossy(&buf[..n]);
            assert!(chunk.contains("200 OK"), "unexpected SSE response: {chunk}");
            assert!(chunk.to_ascii_lowercase().contains("text/event-stream"));
        }

        // DELETE /mcp closes session
        let (status, _, _) = http_request_authed(
            addr,
            &token,
            "DELETE",
            "/mcp",
            &[("Mcp-Session-Id", &session_id)],
            "",
        );
        assert_eq!(status, 200);

        // Reusing closed session returns 404
        let (status, _, _) = http_request_authed(
            addr,
            &token,
            "POST",
            "/mcp",
            &[
                ("Content-Type", "application/json"),
                ("Mcp-Session-Id", &session_id),
            ],
            r#"{"jsonrpc":"2.0","id":3,"method":"ping"}"#,
        );
        assert_eq!(status, 404);

        server.shutdown();
    }

    #[test]
    fn http_server_enforces_host_origin_and_bearer_auth_security() {
        let shared = Arc::new(SharedState::new());
        shared.set_phase(SessionPhase::Edit);
        let (tx, _rx) = std_mpsc::channel();
        let router = Arc::new(McpRouter::new(Arc::clone(&shared), tx));

        let mut server =
            HttpServer::start(SocketAddr::from((Ipv4Addr::LOCALHOST, 0)), shared, router).unwrap();
        let addr = server.addr();
        let port = addr.port();
        let token = server.auth_token().to_string();
        let valid_host = format!("127.0.0.1:{port}");
        let valid_auth = format!("Bearer {token}");
        let ping_body = r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#;

        // 1. Missing Bearer token -> 401 Unauthorized (with WWW-Authenticate)
        let (status, head, _) = http_request_raw(
            addr,
            "POST",
            "/mcp",
            Some(&valid_host),
            &[("Content-Type", "application/json")],
            ping_body,
        );
        assert_eq!(status, 401);
        assert!(
            extract_header(&head, "www-authenticate")
                .unwrap_or_default()
                .contains("Bearer")
        );

        // Missing Bearer token on /health -> 401 Unauthorized
        let (status, _, _) = http_request_raw(addr, "GET", "/health", Some(&valid_host), &[], "");
        assert_eq!(status, 401);

        // Wrong Bearer token -> 401 Unauthorized
        let (status, _, _) = http_request_raw(
            addr,
            "POST",
            "/mcp",
            Some(&valid_host),
            &[
                ("Content-Type", "application/json"),
                ("Authorization", "Bearer wrong-token-value"),
            ],
            ping_body,
        );
        assert_eq!(status, 401);

        // Wrong auth scheme -> 401 Unauthorized
        let basic_auth = format!("Basic {token}");
        let (status, _, _) = http_request_raw(
            addr,
            "POST",
            "/mcp",
            Some(&valid_host),
            &[
                ("Content-Type", "application/json"),
                ("Authorization", &basic_auth),
            ],
            ping_body,
        );
        assert_eq!(status, 401);

        // 2. Evil / external Origin -> 403 Forbidden (even with valid Host & valid Bearer token)
        for bad_origin in [
            "https://evil.example",
            "http://attacker.local",
            "null",
            "https://127.0.0.1:8080",
            &format!("https://127.0.0.1:{port}"),
            &format!("http://127.0.0.1:{port}/"),
            &format!("http://127.0.0.1:{}.evil.com", port),
            &format!("http://localhost:{}", port.wrapping_add(1).max(1)),
        ] {
            let (status, _, _) = http_request_raw(
                addr,
                "POST",
                "/mcp",
                Some(&valid_host),
                &[
                    ("Content-Type", "application/json"),
                    ("Authorization", &valid_auth),
                    ("Origin", bad_origin),
                ],
                ping_body,
            );
            assert_eq!(
                status, 403,
                "expected 403 Forbidden for evil Origin '{bad_origin}', got {status}"
            );
        }

        // 3. DNS-rebinding / invalid Host -> 403 Forbidden (even with valid Bearer token)
        let wrong_port_host = format!("localhost:{}", port.wrapping_add(1).max(1));
        for bad_host in [
            "evil.example:8080",
            "127.0.0.1.evil.com",
            &format!("127.0.0.1.evil.com:{port}"),
            "localhost",
            "127.0.0.1",
            &wrong_port_host,
            &format!("127.0.0.2:{port}"),
            &format!("0.0.0.0:{port}"),
        ] {
            let (status, _, _) = http_request_raw(
                addr,
                "POST",
                "/mcp",
                Some(bad_host),
                &[
                    ("Content-Type", "application/json"),
                    ("Authorization", &valid_auth),
                ],
                ping_body,
            );
            assert_eq!(
                status, 403,
                "expected 403 Forbidden for bad Host '{bad_host}', got {status}"
            );
        }

        // Duplicate Origin header -> 403 Forbidden
        let good_origin = format!("http://127.0.0.1:{port}");
        let (status, _, _) = http_request_raw(
            addr,
            "POST",
            "/mcp",
            Some(&valid_host),
            &[
                ("Content-Type", "application/json"),
                ("Authorization", &valid_auth),
                ("Origin", &good_origin),
                ("Origin", "https://evil.example"),
            ],
            ping_body,
        );
        assert_eq!(status, 403);

        // Missing Host header -> 403 (or 400 from HTTP/1.1 parser)
        let (status, _, _) = http_request_raw(
            addr,
            "POST",
            "/mcp",
            None,
            &[
                ("Content-Type", "application/json"),
                ("Authorization", &valid_auth),
            ],
            ping_body,
        );
        assert!(
            status == 400 || status == 403,
            "missing Host must be rejected with 400/403, got {status}"
        );

        // Duplicate Host header -> 403 (or 400 from HTTP/1.1 parser)
        let (status, _, _) = http_request_raw(
            addr,
            "POST",
            "/mcp",
            Some(&valid_host),
            &[
                ("Host", "evil.example:8080"),
                ("Content-Type", "application/json"),
                ("Authorization", &valid_auth),
            ],
            ping_body,
        );
        assert!(
            status == 400 || status == 403,
            "duplicate Host must be rejected with 400/403, got {status}"
        );

        // Duplicate Authorization header -> 401 Unauthorized
        let (status, _, _) = http_request_raw(
            addr,
            "POST",
            "/mcp",
            Some(&valid_host),
            &[
                ("Content-Type", "application/json"),
                ("Authorization", &valid_auth),
                ("Authorization", &valid_auth),
            ],
            ping_body,
        );
        assert_eq!(status, 401);

        // Unauthenticated unknown route -> 401 Unauthorized (never leaks 404 before auth)
        let (status, _, _) =
            http_request_raw(addr, "GET", "/does-not-exist", Some(&valid_host), &[], "");
        assert_eq!(status, 401);

        // Cross-origin OPTIONS preflight -> 403 Forbidden
        let (status, _, _) = http_request_raw(
            addr,
            "OPTIONS",
            "/mcp",
            Some(&valid_host),
            &[("Origin", "https://evil.example")],
            "",
        );
        assert_eq!(status, 403);

        // 4. Valid loopback Host + valid Bearer token with NO Origin -> 200 OK
        for good_host in [
            format!("127.0.0.1:{port}"),
            format!("localhost:{port}"),
            format!("LOCALHOST:{port}"),
            format!("[::1]:{port}"),
        ] {
            let (status, _, body) = http_request_raw(
                addr,
                "POST",
                "/mcp",
                Some(&good_host),
                &[
                    ("Content-Type", "application/json"),
                    ("Authorization", &valid_auth),
                ],
                ping_body,
            );
            assert_eq!(
                status, 200,
                "expected 200 OK for valid Host '{good_host}', got {status}"
            );
            let parsed: Value = serde_json::from_str(&body).unwrap();
            assert_eq!(parsed["result"], json!({}));
        }

        // 5. Valid loopback Host + valid Bearer token + matching loopback Origin -> 200 OK
        for matching_origin in [
            format!("http://127.0.0.1:{port}"),
            format!("http://localhost:{port}"),
            format!("http://[::1]:{port}"),
        ] {
            let (status, _, _) = http_request_raw(
                addr,
                "POST",
                "/mcp",
                Some(&valid_host),
                &[
                    ("Content-Type", "application/json"),
                    ("Authorization", &valid_auth),
                    ("Origin", &matching_origin),
                ],
                ping_body,
            );
            assert_eq!(
                status, 200,
                "expected 200 OK for matching Origin '{matching_origin}', got {status}"
            );
        }

        server.shutdown();
    }

    #[test]
    fn constant_time_eq_and_random_tokens_behave_correctly() {
        assert!(constant_time_eq(b"secret-token", b"secret-token"));
        assert!(!constant_time_eq(b"secret-token", b"secret-tokeN"));
        assert!(!constant_time_eq(b"secret-token", b"secret-toke"));
        assert!(!constant_time_eq(b"secret-token", b"secret-token-extra"));
        assert!(!constant_time_eq(b"secret-token", b""));
        assert!(constant_time_eq(b"", b""));

        let t1 = generate_auth_token().unwrap();
        let t2 = generate_auth_token().unwrap();
        assert_eq!(t1.len(), 64);
        assert_eq!(t2.len(), 64);
        assert_ne!(t1, t2);
        assert!(validate_configured_token("invalid token").is_err());
        assert!(validate_configured_token("").is_err());
        assert!(validate_configured_token("non-ascii-\u{00e9}").is_err());
        assert!(validate_configured_token("valid-token_123").is_ok());

        // Non-loopback bind addresses must be refused at startup.
        let shared = Arc::new(SharedState::new());
        let (tx, _rx) = std_mpsc::channel();
        let router = Arc::new(McpRouter::new(Arc::clone(&shared), tx));
        assert!(
            HttpServer::start(SocketAddr::from((Ipv4Addr::UNSPECIFIED, 0)), shared, router)
                .is_err()
        );

        // Direct unit coverage for port-80 and malformed host authorities.
        let addr_80 = SocketAddr::from((Ipv4Addr::LOCALHOST, 80));
        assert!(is_allowed_loopback_host("localhost", addr_80));
        assert!(is_allowed_loopback_host("127.0.0.1", addr_80));
        assert!(is_allowed_loopback_host("[::1]", addr_80));
        assert!(is_allowed_loopback_host("127.0.0.1:80", addr_80));
        let addr_8080 = SocketAddr::from((Ipv4Addr::LOCALHOST, 8080));
        assert!(!is_allowed_loopback_host("127.0.0.1:08080", addr_8080));
        assert!(!is_allowed_loopback_host(" 127.0.0.1:8080", addr_8080));
        assert!(!is_allowed_loopback_host("user@127.0.0.1:8080", addr_8080));
        assert!(!is_allowed_loopback_host("127.0.0.2:8080", addr_8080));
        let alt_loopback = SocketAddr::from((Ipv4Addr::new(127, 0, 0, 2), 8080));
        assert!(is_allowed_loopback_host("127.0.0.2:8080", alt_loopback));
    }

    #[test]
    fn session_file_is_private_0600_and_cleaned_up_only_when_owned() {
        let dir = std::env::temp_dir().join(format!(
            "unbound-mcp-session-test-{}",
            generate_random_hex(8).unwrap()
        ));
        let path = dir.join("EditSession").join("mcp-http.json");
        let tok_a = generate_auth_token().unwrap();
        let tok_b = generate_auth_token().unwrap();
        let url_a = "http://127.0.0.1:12345/mcp";
        let url_b = "http://127.0.0.1:54321/mcp";

        write_session_file(&path, url_a, &tok_a).unwrap();
        let content: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(content["httpUrl"], url_a);
        assert_eq!(content["authToken"], tok_a);
        assert_eq!(content["pid"], std::process::id());

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600, "session file must have 0600 permissions");
            let dir_mode = fs::metadata(path.parent().unwrap())
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(dir_mode, 0o700, "session dir must have 0700 permissions");
        }

        // Wrong token or wrong URL must NOT delete a newer session's file.
        remove_session_file_if_owned(&path, url_a, &tok_b);
        assert!(path.exists());
        remove_session_file_if_owned(&path, url_b, &tok_a);
        assert!(path.exists());

        // Matching pid + url + token deletes it cleanly.
        remove_session_file_if_owned(&path, url_a, &tok_a);
        assert!(!path.exists());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn http_delete_session_cancels_pending_commands_for_that_session_only() {
        use crate::protocol::CommandState;
        use std::thread;

        let shared = Arc::new(SharedState::new());
        shared.set_phase(SessionPhase::Edit);
        let (tx, rx) = std_mpsc::channel();
        let router = Arc::new(McpRouter::new(Arc::clone(&shared), tx));

        let mut server = HttpServer::start(
            SocketAddr::from((Ipv4Addr::LOCALHOST, 0)),
            shared,
            Arc::clone(&router),
        )
        .unwrap();
        let addr = server.addr();
        let token = server.auth_token().to_string();

        // Start session A and enqueue a pending write command.
        let tok_a = token.clone();
        let req_a = thread::spawn(move || {
            http_request_authed(
                addr,
                &tok_a,
                "POST",
                "/mcp",
                &[
                    ("Content-Type", "application/json"),
                    ("Mcp-Session-Id", "http-sess-a"),
                ],
                r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"gameobject_create","arguments":{"name":"A","timeoutMs":5000}}}"#,
            )
        });
        let cmd_a = rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(cmd_a.session_id(), "http-sess-a");

        // Close session A via DELETE /mcp -> pending command is immediately cancelled.
        let (del_status, _, _) = http_request_authed(
            addr,
            &token,
            "DELETE",
            "/mcp",
            &[("Mcp-Session-Id", "http-sess-a")],
            "",
        );
        assert_eq!(del_status, 200);
        assert_eq!(cmd_a.try_claim(), Err(CommandState::Cancelled));

        let (status_a, _, body_a) = req_a.join().unwrap();
        assert_eq!(status_a, 200);
        let val_a: Value = serde_json::from_str(&body_a).unwrap();
        assert_eq!(val_a["result"]["isError"], true);
        let err_a: Value =
            serde_json::from_str(val_a["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(err_a["code"], "cancelled");

        server.shutdown();
    }
}
