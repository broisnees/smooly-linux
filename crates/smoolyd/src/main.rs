//! smoolyd — momentum scrolling and mouse gestures for Hyprland.
//!
//! The shape of it: mice are grabbed at the evdev layer, their reports are rewritten
//! by the engine, and everything is re-emitted on a virtual pointer. That is the only
//! place a Wayland session lets you do this — there is no global input hook above the
//! compositor, by design. Hyprland's IPC fills the one hole that leaves: knowing which
//! window is focused, so games can be excluded.

mod actions;
/// The config model lives in its own crate so the GUI can write what the daemon reads.
mod config {
    pub use smooly_config::*;
}
mod devices;
mod engine;
mod halo;
mod hypr;
mod ipc;
mod keys;
mod output;
mod physics;
mod shake;
mod state;

use anyhow::{Context, Result};
use config::Config;
use engine::{Ctx, Mods, FRAME_HZ};
use output::Output;
use state::Shared;
use std::sync::atomic::Ordering;
use std::sync::mpsc::{channel, Sender};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

const USAGE: &str = "\
smoolyd — momentum scrolling and mouse gestures for Hyprland

usage: smoolyd [options]
  --config <path>   config file (default: ~/.config/smooly/config.toml)
  --list-devices    print what smoolyd sees and would grab, then exit
  --check           parse the config, report problems, then exit
  --try-shake       play the shake effect once, so you can see whether your
                    compositor allows it, then exit
  --version
  --help
";

fn main() -> Result<()> {
    let mut args = std::env::args().skip(1);
    let mut cfg_path = config::default_path();
    let mut list = false;
    let mut check = false;
    let mut try_shake = false;
    while let Some(a) = args.next() {
        match a.as_str() {
            "--config" => cfg_path = args.next().context("--config needs a path")?.into(),
            "--list-devices" => list = true,
            "--check" => check = true,
            "--try-shake" => try_shake = true,
            "--version" => {
                println!("smoolyd {}", env!("CARGO_PKG_VERSION"));
                return Ok(());
            }
            "--help" | "-h" => {
                print!("{USAGE}");
                return Ok(());
            }
            other => anyhow::bail!("unknown argument {other:?}\n\n{USAGE}"),
        }
    }

    let cfg = Config::load(&cfg_path)?;
    if check {
        println!("{} is valid", cfg_path.display());
        return Ok(());
    }
    if list {
        return list_devices(&cfg);
    }
    if try_shake {
        return demo_shake(cfg);
    }

    if !hypr::available() {
        eprintln!(
            "smoolyd: no Hyprland IPC socket — scrolling and buttons will work, but \
             per-app exclusion and the window-management actions will not."
        );
    }

    let out = Output::new()?;
    let shared = Arc::new(Shared::new(cfg, cfg_path, out));

    let (tx, rx) = channel::<actions::Cmd>();
    let (shake_tx, shake_rx) = channel::<shake::Signal>();

    {
        // The action executor needs the virtual devices, not the whole daemon.
        let shared = shared.clone();
        thread::Builder::new()
            .name("actions".into())
            .spawn(move || {
                for cmd in rx {
                    if let Err(e) = actions::run(&cmd, &shared.out) {
                        eprintln!("smoolyd: action {cmd:?} failed: {e:#}");
                    }
                }
            })?;
    }
    {
        let cfg = shared.cfg.read().unwrap().shake.clone();
        thread::Builder::new()
            .name("shake".into())
            .spawn(move || shake::thread(shake_rx, cfg))?;
    }
    {
        let shared = shared.clone();
        thread::Builder::new()
            .name("focus".into())
            .spawn(move || focus_thread(shared))?;
    }
    {
        let shared = shared.clone();
        thread::Builder::new().name("ipc".into()).spawn(move || {
            if let Err(e) = ipc::listen(shared) {
                eprintln!("smoolyd: control socket unavailable: {e:#}");
            }
        })?;
    }
    {
        let shared = shared.clone();
        let tx = tx.clone();
        let shake_tx = shake_tx.clone();
        thread::Builder::new()
            .name("devices".into())
            .spawn(move || supervise_devices(shared, tx, shake_tx))?;
    }

    frame_loop(shared, tx, shake_tx)
}

fn list_devices(cfg: &Config) -> Result<()> {
    for (path, dev) in devices::enumerate() {
        let name = dev.name().unwrap_or("?").to_string();
        let kind = if devices::is_mouse(&dev) {
            if devices::wanted(&dev, cfg) {
                "mouse    (will grab)"
            } else if devices::is_virtual(&dev) {
                "mouse    (virtual, left alone)"
            } else {
                "mouse    (filtered out)"
            }
        } else if devices::is_keyboard(&dev) {
            "keyboard (read only)"
        } else {
            "ignored"
        };
        println!("{kind}  {}  {name}", path.display());
    }
    Ok(())
}

/// Play the shake effect once and exit, without touching a single input device.
/// The overlay is the one part of smooly whose availability depends on the
/// compositor, so it is worth being able to answer "does it work here?" directly.
fn demo_shake(cfg: Config) -> Result<()> {
    let (tx, rx) = channel::<shake::Signal>();
    let shake_cfg = cfg.shake.clone();
    let handle = thread::spawn(move || shake::thread(rx, shake_cfg));
    shake::poke(&tx, cfg.shake.hold_ms);
    thread::sleep(Duration::from_millis(cfg.shake.hold_ms + 600));
    drop(tx);
    let _ = handle.join();
    Ok(())
}

/// Follow Hyprland focus so `[exclude]` can be honoured, reconnecting if it restarts.
fn focus_thread(shared: Arc<Shared>) {
    loop {
        if let Ok(class) = hypr::active_class() {
            shared.set_focus(&class);
        }
        let s = shared.clone();
        if hypr::watch_focus(|class| s.set_focus(class)).is_err() {
            thread::sleep(Duration::from_secs(2));
        }
        thread::sleep(Duration::from_millis(500));
    }
}

/// Rescan for devices on a timer. This is also how hotplug works: plug a mouse in and
/// it is grabbed within a couple of seconds, with no udev dependency to carry.
fn supervise_devices(
    shared: Arc<Shared>,
    tx: Sender<actions::Cmd>,
    shake_tx: Sender<shake::Signal>,
) {
    loop {
        let cfg = shared.cfg.read().unwrap().clone();
        for (path, dev) in devices::enumerate() {
            if shared.taken.lock().unwrap().contains(&path) {
                continue;
            }
            let mouse = devices::is_mouse(&dev) && devices::wanted(&dev, &cfg);
            let keyboard = !mouse && devices::is_keyboard(&dev);
            if !mouse && !keyboard {
                continue;
            }
            shared.taken.lock().unwrap().insert(path.clone());
            let worker = shared.clone();
            let (tx, shake_tx) = (tx.clone(), shake_tx.clone());
            let name = dev.name().unwrap_or("?").to_string();
            let label = if mouse { "mouse" } else { "keyboard" };
            let node = path.clone();
            let spawned = thread::Builder::new()
                .name(format!("{label}:{name}"))
                .spawn(move || {
                    let r = if mouse {
                        mouse_thread(&worker, dev, &name, tx, shake_tx)
                    } else {
                        keyboard_thread(&worker, dev)
                    };
                    if let Err(e) = r {
                        eprintln!("smoolyd: {label} {name:?} stopped: {e:#}");
                    }
                    worker.taken.lock().unwrap().remove(&node);
                    worker.grabbed.lock().unwrap().retain(|n| n != &name);
                });
            if spawned.is_err() {
                shared.taken.lock().unwrap().remove(&path);
            }
        }
        thread::sleep(Duration::from_secs(2));
    }
}

fn mouse_thread(
    shared: &Arc<Shared>,
    mut dev: evdev::Device,
    name: &str,
    tx: Sender<actions::Cmd>,
    shake_tx: Sender<shake::Signal>,
) -> Result<()> {
    dev.grab()
        .with_context(|| format!("grabbing {name:?} (is another remapper running?)"))?;
    shared.grabbed.lock().unwrap().push(name.to_string());
    eprintln!("smoolyd: grabbed {name:?}");

    devices::pump(&mut dev, |report| {
        let cfg = shared.cfg.read().unwrap();
        let ctx = Ctx {
            cfg: &cfg,
            out: &shared.out,
            tx: &tx,
            shake: &shake_tx,
            mods: Mods::from_bits(shared.mods.load(Ordering::Relaxed)),
            excluded: shared.excluded.load(Ordering::Relaxed)
                || shared.paused.load(Ordering::Relaxed),
        };
        let mut eng = shared.eng.lock().unwrap();
        eng.on_report(report, &ctx)?;
        let busy = eng.is_busy();
        drop(eng);
        drop(cfg);
        if busy {
            shared.waker.wake();
        }
        Ok(true)
    })
}

/// Read-only. Keyboards are never grabbed — we only need to know whether Ctrl,
/// Shift or Alt is down so the wheel can honour the `[scroll]` modifier settings.
fn keyboard_thread(shared: &Arc<Shared>, mut dev: evdev::Device) -> Result<()> {
    devices::pump(&mut dev, |report| {
        for (code, value) in report.keys {
            let Some(m) = keys::modifier_of(code) else {
                continue;
            };
            let bit = Mods::bit(m);
            if value == 0 {
                shared.mods.fetch_and(!bit, Ordering::Relaxed);
            } else {
                shared.mods.fetch_or(bit, Ordering::Relaxed);
            }
        }
        Ok(true)
    })
}

/// The animation thread. Paces to an *absolute* frame deadline so emissions go out
/// evenly spaced — sleeping a fixed amount after variable work makes the period
/// drift — and parks entirely when there is nothing in flight.
fn frame_loop(
    shared: Arc<Shared>,
    tx: Sender<actions::Cmd>,
    shake_tx: Sender<shake::Signal>,
) -> Result<()> {
    let frame = Duration::from_secs_f64(1.0 / FRAME_HZ as f64);
    let mut prev = Instant::now();
    let mut next_due: Option<Instant> = None;

    loop {
        let now = Instant::now();
        let dt_ms = (now.duration_since(prev).as_secs_f64() * 1000.0).min(100.0);
        prev = now;

        let busy = {
            let cfg = shared.cfg.read().unwrap();
            let ctx = Ctx {
                cfg: &cfg,
                out: &shared.out,
                tx: &tx,
                shake: &shake_tx,
                mods: Mods::from_bits(shared.mods.load(Ordering::Relaxed)),
                excluded: shared.excluded.load(Ordering::Relaxed),
            };
            shared.eng.lock().unwrap().tick(dt_ms, &ctx)?
        };

        if !busy {
            next_due = None;
            shared.waker.park(Duration::from_millis(100));
            prev = Instant::now(); // don't count the park as animation time
            continue;
        }

        let due = match next_due {
            None => now + frame,
            Some(d) => {
                let d = d + frame;
                if d < now {
                    now + frame // re-anchor after a stall
                } else {
                    d
                }
            }
        };
        next_due = Some(due);
        let wait = due.saturating_duration_since(Instant::now());
        if !wait.is_zero() {
            thread::sleep(wait);
        }
    }
}
