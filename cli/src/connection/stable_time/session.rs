//! Keep one idle service client per process. Each observation sends a fresh
//! get_time request. Concurrent observers can proceed on independent pipes.
use super::*;
use std::os::fd::AsRawFd;
use std::sync::Mutex;

static IDLE: Mutex<Option<Session>> = Mutex::new(None);

struct Session {
    client: Client,
    child: ClientChild,
    next_id: u64,
}

pub(super) fn observe(client: &Client) -> Result<Observation, &'static str> {
    let deadline = Instant::now() + CLIENT_WAIT;
    let cached = IDLE
        .lock()
        .map_err(|_| "stable_time_client_transport_unavailable")?
        .take();
    let mut session = match cached {
        Some(session)
            if session.client.binary == client.binary && session.client.config == client.config =>
        {
            session
        }
        _ => Session::start(client)?,
    };
    let previously_connected = session.next_id != 2;
    let reply = match session.request(deadline) {
        Err("stable_time_client_input_failed" | "stable_time_client_response_unavailable")
            if previously_connected && Instant::now() < deadline =>
        {
            // A previously working client exited between observations.
            drop(session);
            session = Session::start(client)?;
            session.request(deadline)?
        }
        other => other?,
    };
    let observation = decode_reply(&reply)?;
    if let Ok(mut slot) = IDLE.lock() {
        if slot.is_none() {
            *slot = Some(session);
        }
    }
    Ok(observation)
}

impl Session {
    fn start(client: &Client) -> Result<Self, &'static str> {
        let child = Command::new(&client.binary)
            .arg("mcp")
            .arg(&client.config)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|_| "stable_time_client_start_failed")?;
        Ok(Self {
            client: client.clone(),
            child: ClientChild(child),
            next_id: 2,
        })
    }

    fn request(&mut self, deadline: Instant) -> Result<Value, &'static str> {
        let id = self.next_id;
        self.next_id += 1;
        let mut request = String::new();
        if id == 2 {
            request.push_str(INITIALIZE);
        }
        request.push_str(&format!(r#"{{"jsonrpc":"2.0","id":{id},"method":"tools/call","params":{{"name":"get_time","arguments":{{}}}}}}"#));
        request.push('\n');
        let stdin = self
            .child
            .0
            .stdin
            .as_mut()
            .ok_or("stable_time_client_input_unavailable")?;
        // One writer, and the entire request fits within PIPE_BUF.
        ready(stdin, libc::POLLOUT, deadline)?;
        stdin
            .write_all(request.as_bytes())
            .map_err(|_| "stable_time_client_input_failed")?;
        let stdout = self
            .child
            .0
            .stdout
            .as_mut()
            .ok_or("stable_time_client_response_unavailable")?;
        let mut bytes = Vec::new();
        let mut start = 0;
        loop {
            ready(stdout, libc::POLLIN, deadline)?;
            let mut chunk = [0; 4096];
            let count = stdout
                .read(&mut chunk)
                .map_err(|_| "stable_time_client_response_unavailable")?;
            if count == 0 {
                return Err("stable_time_client_response_unavailable");
            }
            if bytes.len() + count > MAX_RESPONSE_BYTES {
                return Err("stable_time_client_response_too_large");
            }
            bytes.extend_from_slice(&chunk[..count]);
            while let Some(end) = bytes[start..].iter().position(|b| *b == b'\n') {
                let line = &bytes[start..start + end];
                start += end + 1;
                let reply: Value = serde_json::from_slice(line)
                    .map_err(|_| "stable_time_client_response_invalid")?;
                if reply["id"].as_u64() == Some(id) {
                    return Ok(reply);
                }
            }
        }
    }
}

fn ready(
    pipe: &impl AsRawFd,
    events: libc::c_short,
    deadline: Instant,
) -> Result<(), &'static str> {
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err("stable_time_client_timeout");
        }
        let mut fd = libc::pollfd {
            fd: pipe.as_raw_fd(),
            events,
            revents: 0,
        };
        // SAFETY: poll receives one initialized descriptor for the lifetime of this borrow.
        let n = unsafe { libc::poll(&mut fd, 1, remaining.as_millis().max(1) as i32) };
        if n > 0 {
            return Ok(());
        }
        if n < 0 && std::io::Error::last_os_error().kind() != std::io::ErrorKind::Interrupted {
            return Err("stable_time_client_transport_unavailable");
        }
    }
}
