//! Paths shared with the rest of Flux, the control socket client and `flux-audio start`.

use std::fs::{DirBuilder, OpenOptions};
use std::io::{Read, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Duration;

fn env_or(name: &str, fallback: &str) -> String {
    match std::env::var(name) {
        Ok(v) if !v.is_empty() => v,
        _ => fallback.to_string(),
    }
}

fn home() -> String {
    env_or("HOME", "/tmp")
}

pub fn socket_path() -> String {
    let runtime = env_or("XDG_RUNTIME_DIR", "");
    if !runtime.is_empty() {
        return format!("{runtime}/flux-audio.sock");
    }
    // SAFETY: getuid cannot fail.
    format!("/tmp/flux-audio-{}.sock", unsafe { libc::getuid() })
}

/// Where the current output is published for the rest of Flux.
pub fn runtime_dir() -> String {
    format!("{}/flux", env_or("XDG_RUNTIME_DIR", "/tmp"))
}

/// Where the settings and the log of a detached daemon live.
pub fn state_dir() -> String {
    format!("{}/flux", env_or("XDG_STATE_HOME", &format!("{}/.local/state", home())))
}

/// Creates the directory and its parents, mode 0755. Failures show up when the files are written.
pub fn make_dirs(path: &str) {
    let _ = DirBuilder::new().recursive(true).mode(0o755).create(path);
}

/// Sends one command line to the daemon and returns its reply without the line end, or None when no
/// daemon accepts the connection. Waits at most a second for each read and write.
pub fn request(line: &str) -> Option<String> {
    let mut stream = UnixStream::connect(socket_path()).ok()?;
    let timeout = Some(Duration::from_secs(1));
    let _ = stream.set_read_timeout(timeout);
    let _ = stream.set_write_timeout(timeout);
    stream.write_all(format!("{line}\n").as_bytes()).ok()?;
    let mut reply = Vec::new();
    let mut buf = [0u8; 512];
    while let Ok(n @ 1..) = stream.read(&mut buf) {
        reply.extend_from_slice(&buf[..n]);
        if reply.contains(&b'\n') {
            break;
        }
    }
    let mut reply = String::from_utf8_lossy(&reply).into_owned();
    while reply.ends_with(['\n', '\r']) {
        reply.pop();
    }
    Some(reply)
}

/// Starts `exe daemon` in a new session with its output in `audio.log`, unless a daemon already answers,
/// and waits up to three seconds for it to answer.
pub fn start_detached(exe: &Path) -> i32 {
    if request("ping").is_some() {
        return 0;
    }

    let dir = state_dir();
    make_dirs(&dir);
    let log = OpenOptions::new().write(true).create(true).truncate(true).mode(0o644).open(format!("{dir}/audio.log"));
    let mut command = Command::new(exe);
    command.arg("daemon").stdin(Stdio::null());
    if let Ok(log) = log {
        if let Ok(err) = log.try_clone() {
            command.stderr(err);
        }
        command.stdout(log);
    }
    // SAFETY: setsid is async-signal-safe.
    unsafe {
        command.pre_exec(|| {
            libc::setsid();
            Ok(())
        });
    }
    if command.spawn().is_err() {
        return 1;
    }

    for _ in 0..60 {
        std::thread::sleep(Duration::from_millis(50));
        if request("ping").is_some() {
            return 0;
        }
    }
    1
}
