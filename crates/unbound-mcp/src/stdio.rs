use crate::protocol::Router;
use anyhow::Result;
use std::{
    fs::File,
    io::{self, BufRead, BufReader, Write},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle},
};

pub struct StdioTransport {
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl StdioTransport {
    /// Duplicates process stdout onto a dedicated [`File`] and redirects fd 1 to stderr (fd 2)
    /// so all engine, runtime, and native stdout writes go to stderr instead of corrupting
    /// the MCP JSON-RPC stdout stream.
    #[cfg(unix)]
    pub fn redirect_stdout_to_stderr() -> Result<File> {
        use std::os::fd::FromRawFd;

        let _ = io::stdout().flush();

        let saved_fd = unsafe { libc::dup(libc::STDOUT_FILENO) };
        if saved_fd < 0 {
            return Err(io::Error::last_os_error().into());
        }

        // Prevent child processes from inheriting the MCP protocol stdout pipe.
        unsafe {
            let flags = libc::fcntl(saved_fd, libc::F_GETFD);
            if flags >= 0 {
                let _ = libc::fcntl(saved_fd, libc::F_SETFD, flags | libc::FD_CLOEXEC);
            }
        }

        if unsafe { libc::dup2(libc::STDERR_FILENO, libc::STDOUT_FILENO) } < 0 {
            let err = io::Error::last_os_error();
            unsafe {
                libc::close(saved_fd);
            }
            return Err(err.into());
        }

        Ok(unsafe { File::from_raw_fd(saved_fd) })
    }

    /// Fallback for non-Unix targets where stdout fd duplication is unavailable.
    #[cfg(not(unix))]
    pub fn redirect_stdout_to_stderr() -> Result<File> {
        anyhow::bail!("stdout fd redirection is only supported on Unix platforms")
    }

    /// Spawns the stdio reader/writer loop against process stdin and the dedicated MCP stdout file.
    pub fn spawn_stdio<F>(stdout_file: File, router: Arc<Router>, on_eof: F) -> Result<Self>
    where
        F: FnOnce() + Send + 'static,
    {
        let reader = BufReader::new(io::stdin());
        Self::spawn(reader, stdout_file, router, on_eof)
    }

    /// Spawns the stdio transport loop over arbitrary buffered reader and writer streams.
    pub fn spawn<R, W, F>(
        mut reader: R,
        mut writer: W,
        router: Arc<Router>,
        on_eof: F,
    ) -> Result<Self>
    where
        R: BufRead + Send + 'static,
        W: Write + Send + 'static,
        F: FnOnce() + Send + 'static,
    {
        let stop = Arc::new(AtomicBool::new(false));
        let thread_stop = Arc::clone(&stop);

        let handle = thread::Builder::new()
            .name("unbound-mcp-stdio".to_string())
            .spawn(move || {
                let mut line = String::new();
                while !thread_stop.load(Ordering::Relaxed) {
                    line.clear();
                    let read_bytes = match reader.read_line(&mut line) {
                        Ok(n) => n,
                        Err(err) => {
                            tracing::debug!("MCP stdio read error: {err}");
                            break;
                        }
                    };
                    if read_bytes == 0 {
                        break;
                    }

                    let trimmed = line.trim();
                    if trimmed.is_empty() {
                        continue;
                    }

                    // Support both standard MCP newline-delimited JSON-RPC and
                    // LSP-style Content-Length framed messages.
                    let payload = if let Some(len) = parse_content_length_header(trimmed) {
                        match read_lsp_framed_body(&mut reader, len) {
                            Ok(body) => body,
                            Err(err) => {
                                tracing::debug!("MCP stdio framed read error: {err}");
                                break;
                            }
                        }
                    } else {
                        trimmed.to_string()
                    };

                    if let Some(response) = router.handle_message(&payload) {
                        if let Err(err) = writeln!(writer, "{response}") {
                            tracing::debug!("MCP stdio write error: {err}");
                            break;
                        }
                        if let Err(err) = writer.flush() {
                            tracing::debug!("MCP stdio flush error: {err}");
                            break;
                        }
                    }
                }
                on_eof();
            })?;

        Ok(Self {
            stop,
            handle: Some(handle),
        })
    }

    pub fn request_stop(&self) {
        self.stop.store(true, Ordering::SeqCst);
    }

    pub fn join(mut self) {
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for StdioTransport {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
    }
}

fn parse_content_length_header(line: &str) -> Option<usize> {
    let (key, val) = line.split_once(':')?;
    if key.trim().eq_ignore_ascii_case("content-length") {
        val.trim().parse::<usize>().ok()
    } else {
        None
    }
}

const MAX_LSP_BODY_BYTES: usize = 16 * 1024 * 1024;

fn read_lsp_framed_body<R: BufRead>(reader: &mut R, content_length: usize) -> io::Result<String> {
    if content_length > MAX_LSP_BODY_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!(
                "Content-Length {content_length} exceeds maximum allowed size ({MAX_LSP_BODY_BYTES} bytes)"
            ),
        ));
    }
    let mut header_line = String::new();
    loop {
        header_line.clear();
        let n = reader.read_line(&mut header_line)?;
        if n == 0 {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "EOF while reading Content-Length headers",
            ));
        }
        if header_line == "\r\n" || header_line == "\n" {
            break;
        }
    }
    let mut buf = vec![0u8; content_length];
    reader.read_exact(&mut buf)?;
    String::from_utf8(buf).map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::SharedState;
    use serde_json::Value;
    use std::{
        io::Cursor,
        sync::{Mutex, mpsc},
    };

    #[derive(Clone, Default)]
    struct SharedWriter(Arc<Mutex<Vec<u8>>>);

    impl Write for SharedWriter {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(buf);
            Ok(buf.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn stdio_transport_handles_newline_and_content_length_and_eof() {
        let shared = Arc::new(SharedState::new());
        let (tx, _rx) = mpsc::channel();
        let router = Arc::new(Router::new(shared, tx));

        let ping_body = r#"{"jsonrpc":"2.0","id":2,"method":"ping"}"#;
        let input = format!(
            "{}\n{}\nContent-Length: {}\r\n\r\n{}",
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-03-26"}}"#,
            r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
            ping_body.len(),
            ping_body
        );

        let writer = SharedWriter::default();
        let eof_called = Arc::new(AtomicBool::new(false));
        let eof_flag = Arc::clone(&eof_called);

        let transport = StdioTransport::spawn(
            Cursor::new(input.into_bytes()),
            writer.clone(),
            router,
            move || {
                eof_flag.store(true, Ordering::SeqCst);
            },
        )
        .unwrap();
        transport.join();

        assert!(eof_called.load(Ordering::SeqCst));

        let output = String::from_utf8(writer.0.lock().unwrap().clone()).unwrap();
        let lines: Vec<&str> = output.lines().collect();
        assert_eq!(lines.len(), 2);

        let resp1: Value = serde_json::from_str(lines[0]).unwrap();
        assert_eq!(resp1["id"], 1);
        assert_eq!(resp1["result"]["protocolVersion"], "2025-03-26");

        let resp2: Value = serde_json::from_str(lines[1]).unwrap();
        assert_eq!(resp2["id"], 2);
        assert_eq!(resp2["result"], serde_json::json!({}));
    }
}
