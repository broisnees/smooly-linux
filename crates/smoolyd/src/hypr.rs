//! Hyprland IPC.
//!
//! Two things need it. Per-app exclusion, because below the compositor there is no
//! such thing as "the focused window" — the only way an evdev-level daemon can know
//! it is to be told, and Hyprland's event socket tells us. And dispatching the
//! window-management actions (workspace, overview) a button can be bound to.

use anyhow::{bail, Context, Result};
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;

fn socket_dir() -> Result<PathBuf> {
    let runtime = std::env::var("XDG_RUNTIME_DIR").context("XDG_RUNTIME_DIR is not set")?;
    let sig = std::env::var("HYPRLAND_INSTANCE_SIGNATURE")
        .context("HYPRLAND_INSTANCE_SIGNATURE is not set — is this a Hyprland session?")?;
    Ok(PathBuf::from(runtime).join("hypr").join(sig))
}

pub fn available() -> bool {
    socket_dir().is_ok_and(|d| d.join(".socket.sock").exists())
}

/// Send a command on the request socket and return its reply.
pub fn request(cmd: &str) -> Result<String> {
    let mut sock = UnixStream::connect(socket_dir()?.join(".socket.sock"))
        .context("connecting to the Hyprland request socket")?;
    sock.write_all(cmd.as_bytes())?;
    sock.flush()?;
    let mut out = String::new();
    sock.read_to_string(&mut out)?;
    Ok(out)
}

pub fn dispatch(args: &str) -> Result<()> {
    let reply = request(&format!("dispatch {args}"))?;
    if reply.trim() != "ok" && !reply.trim().is_empty() {
        bail!("hyprland rejected `dispatch {args}`: {}", reply.trim());
    }
    Ok(())
}

/// Set a config value at runtime (used by the `zoom` shake effect).
pub fn keyword(key: &str, value: &str) -> Result<()> {
    request(&format!("keyword {key} {value}")).map(|_| ())
}

/// Current pointer position in layout coordinates.
pub fn cursor_pos() -> Result<(f64, f64)> {
    let reply = request("cursorpos")?;
    let (x, y) = reply
        .trim()
        .split_once(',')
        .context("unexpected cursorpos reply")?;
    Ok((x.trim().parse()?, y.trim().parse()?))
}

/// The class of the currently focused window, or `""` when nothing is focused.
pub fn active_class() -> Result<String> {
    let reply = request("activewindow")?;
    for line in reply.lines() {
        if let Some(rest) = line.trim().strip_prefix("class: ") {
            return Ok(rest.trim().to_string());
        }
    }
    Ok(String::new())
}

/// Follow the event socket and call `on_class` every time focus moves. Blocks until
/// the socket closes (Hyprland exiting), so callers should run it on its own thread
/// and reconnect.
pub fn watch_focus<F: FnMut(&str)>(mut on_class: F) -> Result<()> {
    let sock = UnixStream::connect(socket_dir()?.join(".socket2.sock"))
        .context("connecting to the Hyprland event socket")?;
    let reader = BufReader::new(sock);
    for line in reader.lines() {
        let line = line?;
        // `activewindow>>class,title` — the title may itself contain commas.
        if let Some(payload) = line.strip_prefix("activewindow>>") {
            let class = payload.split_once(',').map_or(payload, |(c, _)| c);
            on_class(class);
        } else if line.starts_with("activewindowv2>>,") || line == "activewindow>>," {
            on_class("");
        }
    }
    Ok(())
}
