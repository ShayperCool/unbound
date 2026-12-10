use crate::{protocol::Router as McpRouter, state::SharedState};
use anyhow::{Context, Result};
use axum::{
    Router,
    extract::State,
    http::{HeaderMap, HeaderName, HeaderValue, StatusCode, header},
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
    net::{SocketAddr, TcpListener},
    pin::Pin,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    task::{Context as TaskContext, Poll},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::sync::{mpsc, watch};

pub const MCP_SESSION_ID_HEADER: &str = "mcp-session-id";

#[derive(Clone)]
struct HttpState {
    shared: Arc<SharedState>,
    router: Arc<McpRouter>,
    http_url: String,
    sessions: Arc<SessionTracker>,
    shutdown_rx: watch::Receiver<bool>,
}

struct SessionTracker {
    next_id: AtomicU64,
    active: Mutex<HashSet<String>>,
    closed: Mutex<HashSet<String>>,
}

impl SessionTracker {
    fn new() -> Self {
        Self {
            next_id: AtomicU64::new(1),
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

        let seq = self.next_id.fetch_add(1, Ordering::Relaxed);
        let now_nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos() as u64)
            .unwrap_or(0);
        let pid = std::process::id();
        let id = format!("unbound-{pid:x}-{now_nanos:x}-{seq:x}");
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

pub struct HttpServer {
    addr: SocketAddr,
    http_url: String,
    shutdown_tx: Option<watch::Sender<bool>>,
    runtime: Option<tokio::runtime::Runtime>,
}

impl HttpServer {
    /// Binds `addr` synchronously (supporting ephemeral ports like `127.0.0.1:0`)
    /// and starts the Streamable HTTP MCP server on a background Tokio runtime.
    pub fn start(
        addr: SocketAddr,
        shared: Arc<SharedState>,
        mcp_router: Arc<McpRouter>,
    ) -> Result<Self> {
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
            sessions: Arc::new(SessionTracker::new()),
            shutdown_rx: shutdown_rx.clone(),
        };

        let app = Router::new()
            .route("/", post(post_mcp))
            .route("/mcp", post(post_mcp).get(get_mcp).delete(delete_mcp))
            .route("/health", get(get_health))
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
    let result = tokio::task::spawn_blocking(move || router.handle_message(&body)).await;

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

    fn http_request(
        addr: SocketAddr,
        method: &str,
        path: &str,
        extra_headers: &[(&str, &str)],
        body: &str,
    ) -> (u16, String, String) {
        let mut stream = TcpStream::connect(addr).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut req = format!(
            "{method} {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\nContent-Length: {}\r\n",
            body.len()
        );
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

        let mut server =
            HttpServer::start(SocketAddr::from((Ipv4Addr::LOCALHOST, 0)), shared, router).unwrap();
        let addr = server.addr();
        assert_ne!(addr.port(), 0);

        // GET /health
        let (status, _, body) = http_request(addr, "GET", "/health", &[], "");
        assert_eq!(status, 200);
        let health: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(health["ok"], true);
        assert_eq!(health["phase"], "edit");
        assert_eq!(health["httpUrl"], server.http_url());

        // POST /mcp initialize
        let (status, headers, body) = http_request(
            addr,
            "POST",
            "/mcp",
            &[("Content-Type", "application/json")],
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-03-26"}}"#,
        );
        assert_eq!(status, 200);
        let session_id = extract_header(&headers, MCP_SESSION_ID_HEADER).unwrap();
        let init_val: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(init_val["result"]["serverInfo"]["name"], "unbound-edit");

        // POST / notification -> 202 Accepted
        let (status, _, body) = http_request(
            addr,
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

        // POST /mcp batch
        let (status, _, body) = http_request(
            addr,
            "POST",
            "/mcp",
            &[
                ("Content-Type", "application/json"),
                ("Mcp-Session-Id", &session_id),
            ],
            r#"[{"jsonrpc":"2.0","id":2,"method":"ping"},{"jsonrpc":"2.0","method":"notifications/initialized"}]"#,
        );
        assert_eq!(status, 200);
        let batch: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(batch.as_array().unwrap().len(), 1);
        assert_eq!(batch[0]["id"], 2);

        // GET /mcp SSE initial event
        {
            let mut stream = TcpStream::connect(addr).unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(3)))
                .unwrap();
            let req = format!(
                "GET /mcp HTTP/1.1\r\nHost: localhost\r\nAccept: text/event-stream\r\nMcp-Session-Id: {session_id}\r\n\r\n"
            );
            stream.write_all(req.as_bytes()).unwrap();
            let mut buf = [0u8; 512];
            let n = stream.read(&mut buf).unwrap();
            let chunk = String::from_utf8_lossy(&buf[..n]);
            assert!(chunk.contains("200 OK"));
            assert!(chunk.to_ascii_lowercase().contains("text/event-stream"));
        }

        // DELETE /mcp closes session
        let (status, _, _) = http_request(
            addr,
            "DELETE",
            "/mcp",
            &[("Mcp-Session-Id", &session_id)],
            "",
        );
        assert_eq!(status, 200);

        // Reusing closed session returns 404
        let (status, _, _) = http_request(
            addr,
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
}
