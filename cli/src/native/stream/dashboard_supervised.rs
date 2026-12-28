//! The dashboard exec endpoint for one authenticated, supervisor-bound agent.
#[cfg(unix)]
mod unix {
    use std::ffi::OsStr;
    use std::os::unix::fs::{FileTypeExt, MetadataExt, PermissionsExt};
    use std::path::{Path, PathBuf};
    use std::sync::Arc;
    use std::time::Duration;

    use serde_json::json;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::{UnixListener, UnixStream};
    use tokio::sync::Semaphore;
    use tokio::time::timeout;

    use super::super::dashboard_auth;

    const BODY_LIMIT: usize = 32_768;
    const READ_TIMEOUT: Duration = Duration::from_secs(3);

    type Headers = Vec<(String, String)>;

    pub(super) fn serve(socket: &OsStr) -> Result<(), Box<dyn std::error::Error>> {
        let agent = std::env::var("AGENT_BROWSER_SANITIZER_DASHBOARD_AGENT")?;
        if agent.is_empty() || agent.len() > 160 || agent.chars().any(char::is_control) {
            return Err("invalid agent binding".into());
        }
        let listener_path = PathBuf::from(
            std::env::var_os("AGENT_BROWSER_SANITIZER_DASHBOARD_SOCKET")
                .ok_or("missing private dashboard socket")?,
        );
        let gateway = Path::new(socket);
        let parent = gateway
            .parent()
            .ok_or("missing private session directory")?;
        let directory = parent.symlink_metadata()?;
        let entry = gateway.symlink_metadata()?;
        let uid = unsafe { libc::geteuid() };
        if !gateway.is_absolute()
            || !listener_path.is_absolute()
            || listener_path.parent() != Some(parent)
            || parent.canonicalize()? != parent
            || !directory.is_dir()
            || directory.uid() != uid
            || directory.mode() & 0o077 != 0
            || !entry.file_type().is_socket()
            || entry.uid() != uid
        {
            return Err("invalid private session binding".into());
        }
        let binding = Arc::new((socket.to_owned(), agent));
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?
            .block_on(async {
                let listener = UnixListener::bind(&listener_path)?;
                std::fs::set_permissions(&listener_path, std::fs::Permissions::from_mode(0o600))?;
                println!("ready");
                let slots = Arc::new(Semaphore::new(8));
                loop {
                    let (stream, _) = listener.accept().await?;
                    if let Ok(permit) = slots.clone().try_acquire_owned() {
                        let binding = Arc::clone(&binding);
                        tokio::spawn(async move {
                            handle(stream, &binding.0, &binding.1).await;
                            drop(permit);
                        });
                    }
                }
            })
    }

    async fn handle(mut stream: UnixStream, socket: &OsStr, agent: &str) {
        let result = match timeout(READ_TIMEOUT, request(&mut stream)).await {
            Ok(Some((headers, args))) => {
                let (socket, agent) = (socket.to_owned(), agent.to_owned());
                tokio::task::spawn_blocking(move || {
                    let identity = dashboard_auth::authenticate_headers(&headers).ok()??;
                    if identity.username != agent {
                        return None;
                    }
                    let argv: Vec<_> = args.iter().map(String::as_str).collect();
                    crate::sanitizer::supervised_request(&socket, &argv)
                })
                .await
                .ok()
                .flatten()
            }
            _ => None,
        };
        let (status, body) = match result {
            Some(reply) => (
                "200 OK",
                json!({
                    "success": true, "exit_code": 0, "stdout": reply.to_string(), "stderr": "",
                }),
            ),
            None => ("403 Forbidden", json!({"refused": true})),
        };
        let response = dashboard_auth::json_response(status, body).into_http_bytes();
        let _ = timeout(READ_TIMEOUT, stream.write_all(&response)).await;
    }

    async fn request(stream: &mut UnixStream) -> Option<(Headers, Vec<String>)> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Exec {
            args: Vec<String>,
        }

        let mut bytes = Vec::with_capacity(8192);
        let end = loop {
            let mut chunk = [0; 1024];
            let read = stream.read(&mut chunk).await.ok()?;
            if read == 0 {
                return None;
            }
            bytes.extend_from_slice(&chunk[..read]);
            if let Some(offset) = super::super::http::find_header_end(&bytes) {
                break offset;
            }
            if bytes.len() >= 8192 {
                return None;
            }
        };
        let text = std::str::from_utf8(&bytes[..end]).ok()?;
        let exec_path = matches!(
            text.lines().next()?,
            "POST /api/exec HTTP/1.1" | "POST /api/exec HTTP/1.0"
        );
        let headers = dashboard_auth::parse_headers(text);
        let header = |key| {
            let mut values = headers.iter().filter(|(name, _)| name == key);
            let (_, value) = values.next()?;
            values.next().is_none().then_some(value.as_str())
        };
        if headers.iter().any(|(name, _)| name == "transfer-encoding") {
            return None;
        }
        let size = header("content-length")?.parse::<usize>().ok()?;
        let received = bytes.len() - end;
        if size == 0 || size > BODY_LIMIT || received > size {
            return None;
        }
        bytes.resize(end + size, 0);
        stream.read_exact(&mut bytes[end + received..]).await.ok()?;
        if !exec_path
            || header("content-type") != Some("application/json")
            || header("sec-fetch-site").is_some_and(|site| site != "same-origin" && site != "none")
        {
            return None;
        }
        let args = serde_json::from_slice::<Exec>(&bytes[end..]).ok()?.args;
        approved(&args).then_some((headers, args))
    }

    fn approved(args: &[String]) -> bool {
        let args: Vec<_> = args.iter().map(String::as_str).collect();
        matches!(
            args.as_slice(),
            ["snapshot" | "screenshot"]
                | ["sanitizer", "status"]
                | ["get", "title" | "url"]
                | ["get", "text" | "html" | "value", _]
                | ["is", "visible", _]
                | ["click" | "eval", _]
        ) || matches!(args.as_slice(), ["retained", "read", id] if crate::sanitizer::retained_id(id))
    }
}

pub(crate) fn run_supervised_dashboard(socket: &std::ffi::OsStr) -> i32 {
    #[cfg(unix)]
    if unix::serve(socket).is_ok() {
        return 0;
    }
    #[cfg(not(unix))]
    let _ = socket;
    eprintln!("Supervised dashboard unavailable.");
    1
}
