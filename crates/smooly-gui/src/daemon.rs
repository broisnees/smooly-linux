//! Talking to smoolyd over its control socket — the same one `smoolyctl` uses.
//!
//! The GUI is a config editor plus a remote control; it never duplicates the
//! daemon's state. Whatever it changes, it writes to the file and asks the daemon
//! to re-read it, so the file on disk is always the truth.

use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::time::Duration;

fn socket_path() -> PathBuf {
    let dir = std::env::var("XDG_RUNTIME_DIR").unwrap_or_else(|_| "/tmp".into());
    PathBuf::from(dir).join("smoolyd.sock")
}

pub fn send(cmd: &str) -> Option<String> {
    let mut sock = UnixStream::connect(socket_path()).ok()?;
    // A wedged daemon must not freeze the interface.
    sock.set_read_timeout(Some(Duration::from_millis(500)))
        .ok()?;
    sock.set_write_timeout(Some(Duration::from_millis(500)))
        .ok()?;
    writeln!(sock, "{cmd}").ok()?;
    sock.flush().ok()?;
    let mut reply = String::new();
    sock.read_to_string(&mut reply).ok()?;
    Some(reply.trim_end().to_string())
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum State {
    Running,
    Paused,
    /// `enabled = false` in the config.
    Disabled,
    /// The daemon is not running at all.
    Absent,
}

impl State {
    pub fn read() -> State {
        match send("state").as_deref() {
            Some("running") => State::Running,
            Some("paused") => State::Paused,
            Some("disabled") => State::Disabled,
            _ => State::Absent,
        }
    }

    pub fn title(&self) -> &'static str {
        match self {
            State::Running => "Running",
            State::Paused => "Paused",
            State::Disabled => "Turned off in the config",
            State::Absent => "Not running",
        }
    }

    pub fn subtitle(&self) -> &'static str {
        match self {
            State::Running => "Your mice are grabbed and smoothed",
            State::Paused => "Input is passing through untouched",
            State::Disabled => "Set enabled = true to bring it back",
            State::Absent => "Start it with: systemctl --user start smooly",
        }
    }
}

pub fn devices() -> Vec<String> {
    match send("devices") {
        Some(text) if !text.starts_with("no devices") && !text.starts_with("error:") => text
            .lines()
            .map(|l| l.trim().to_string())
            .filter(|l| !l.is_empty())
            .collect(),
        _ => Vec::new(),
    }
}

pub fn reload() {
    send("reload");
}

pub fn set_paused(paused: bool) {
    send(if paused { "pause" } else { "resume" });
}

/// Window classes of everything currently open, so exclusions can be picked from a
/// list instead of typed from memory.
pub fn open_window_classes() -> Vec<String> {
    let Ok(out) = std::process::Command::new("hyprctl")
        .args(["clients", "-j"])
        .output()
    else {
        return Vec::new();
    };
    let text = String::from_utf8_lossy(&out.stdout);
    let mut classes: Vec<String> = text
        .lines()
        .filter_map(|l| l.trim().strip_prefix("\"class\": \""))
        .filter_map(|l| l.strip_suffix("\","))
        .filter(|c| !c.is_empty())
        .map(str::to_string)
        .collect();
    classes.sort();
    classes.dedup();
    classes
}
