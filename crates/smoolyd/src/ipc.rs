//! The control socket `smoolyctl` talks to.
//!
//! A line in, a block of text out. No daemon should need a client library.

use crate::state::Shared;
use anyhow::{Context, Result};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::Arc;

pub fn socket_path() -> PathBuf {
    let dir = std::env::var("XDG_RUNTIME_DIR").unwrap_or_else(|_| "/tmp".into());
    PathBuf::from(dir).join("smoolyd.sock")
}

pub fn listen(shared: Arc<Shared>) -> Result<()> {
    let path = socket_path();
    // A socket left behind by a killed daemon would block the bind.
    if path.exists() && UnixStream::connect(&path).is_err() {
        std::fs::remove_file(&path).ok();
    }
    let listener = UnixListener::bind(&path)
        .with_context(|| format!("binding the control socket at {}", path.display()))?;

    for stream in listener.incoming() {
        let Ok(stream) = stream else { continue };
        if let Err(e) = serve(stream, &shared) {
            eprintln!("smoolyd: control connection failed: {e:#}");
        }
    }
    Ok(())
}

fn serve(stream: UnixStream, shared: &Arc<Shared>) -> Result<()> {
    let mut reply = stream.try_clone()?;
    let mut lines = BufReader::new(stream).lines();
    let Some(line) = lines.next().transpose()? else {
        return Ok(());
    };
    let text = handle(line.trim(), shared);
    reply.write_all(text.as_bytes())?;
    reply.write_all(b"\n")?;
    Ok(())
}

fn handle(cmd: &str, shared: &Arc<Shared>) -> String {
    match cmd {
        "status" => status(shared),
        // One word, for the settings app polling twice a second: parsing the
        // human-readable `status` block would make its layout an API.
        "state" => state(shared).into(),
        "focused" => shared.focused.lock().unwrap().clone(),
        "pause" => {
            shared.paused.store(true, Ordering::Relaxed);
            "paused".into()
        }
        "resume" => {
            shared.paused.store(false, Ordering::Relaxed);
            "resumed".into()
        }
        "toggle" => {
            let now = !shared.paused.fetch_xor(true, Ordering::Relaxed);
            if now { "paused" } else { "resumed" }.into()
        }
        "reload" => match shared.reload() {
            Ok(()) => format!("reloaded {}", shared.cfg_path.display()),
            Err(e) => format!("error: {e:#}"),
        },
        "devices" => {
            let grabbed = shared.grabbed.lock().unwrap();
            if grabbed.is_empty() {
                "no devices grabbed".into()
            } else {
                grabbed.join("\n")
            }
        }
        "" => String::new(),
        other => format!(
            "error: unknown command {other:?} \
             (try: status state focused pause resume toggle reload devices)"
        ),
    }
}

/// The single word the GUI keys its interface off.
fn state(shared: &Arc<Shared>) -> &'static str {
    if shared.paused.load(Ordering::Relaxed) {
        "paused"
    } else if shared.cfg.read().unwrap().enabled {
        "running"
    } else {
        "disabled"
    }
}

fn status(shared: &Arc<Shared>) -> String {
    let cfg = shared.cfg.read().unwrap();
    let grabbed = shared.grabbed.lock().unwrap();
    let class = shared.focused.lock().unwrap().clone();
    let excluded = shared.excluded.load(Ordering::Relaxed);
    format!(
        "state       {}\n\
         smoothness  {:?}\n\
         speed       {:?}   accel {:?}\n\
         natural     {}     horizontal {}\n\
         shake       {} ({:?})\n\
         focused     {}{}\n\
         buttons     {}\n\
         devices     {}",
        state(shared),
        cfg.scroll.smoothness,
        cfg.scroll.speed,
        cfg.scroll.accel,
        cfg.scroll.natural,
        cfg.scroll.horizontal,
        cfg.shake.enabled,
        cfg.shake.effect,
        if class.is_empty() {
            "-"
        } else {
            class.as_str()
        },
        if excluded { "  (excluded)" } else { "" },
        if cfg.buttons.is_empty() {
            "none mapped".to_string()
        } else {
            cfg.buttons
                .iter()
                .map(|b| format!("{:?}", b.on))
                .collect::<Vec<_>>()
                .join(", ")
        },
        if grabbed.is_empty() {
            "none".to_string()
        } else {
            grabbed.join(", ")
        },
    )
}
