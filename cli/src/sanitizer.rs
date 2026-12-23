//! A supervised agent process has one private command socket. Never enter
//! native dispatch (including daemon, debugger or archive modes) on failure.
use std::ffi::OsString;

pub fn run(socket: OsString) -> i32 {
    #[cfg(unix)]
    if let Ok(result) = exchange(socket) {
        println!("{result}");
        return 0;
    }
    #[cfg(not(unix))]
    let _ = socket;
    eprintln!("Sanitizer withheld this request. Check the supervised session.");
    1
}

#[cfg(unix)]
fn exchange(socket: OsString) -> Result<serde_json::Value, Box<dyn std::error::Error>> {
    use std::io::{BufRead, BufReader, Read, Write};
    use std::os::unix::net::UnixStream;
    use std::time::Duration;
    let mut stream = UnixStream::connect(socket)?;
    let timeout = Some(Duration::from_secs(30));
    stream.set_read_timeout(timeout)?;
    stream.set_write_timeout(timeout)?;
    let args: Vec<_> = std::env::args_os()
        .skip(1)
        .map(|s| s.into_string())
        .collect::<Result<_, _>>()
        .map_err(|_| "invalid argument")?;
    serde_json::to_writer(&stream, &args)?;
    stream.write_all(b"\n")?;
    let mut line = String::new();
    BufReader::new(stream.take(2_000_001)).read_line(&mut line)?;
    if !line.ends_with('\n') {
        return Err("incomplete reply".into());
    }
    let reply: serde_json::Value = serde_json::from_str(&line)?;
    match reply.as_object() {
        Some(obj) if obj.len() == 1 && obj.contains_key("result") => Ok(reply),
        _ => Err("withheld".into()),
    }
}
