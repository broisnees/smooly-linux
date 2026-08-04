//! End-to-end: a synthetic mouse in, the smoothed stream out.
//!
//! Creates a uinput mouse for the daemon to grab, injects exactly one detent, and
//! reads what comes out of the virtual pointer. This is the only test that can
//! prove the thing actually smooths — everything else checks the maths in isolation.
//!
//! Needs `/dev/uinput` (the `input` group), so it is `#[ignore]`d by default:
//!
//!     cargo test --release -- --ignored --nocapture

use evdev::{
    uinput::VirtualDevice, AttributeSet, Device, EventType, InputEvent, KeyCode, RelativeAxisCode,
};
use std::io::Write;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

const SOURCE: &str = "smooly test mouse";
const SINK: &str = "smooly virtual pointer";
/// `speed = "medium"` in the config below.
const STEP: i32 = 150;

struct Daemon(Child);
impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn source_device() -> VirtualDevice {
    let mut buttons = AttributeSet::<KeyCode>::new();
    for b in [KeyCode::BTN_LEFT, KeyCode::BTN_RIGHT, KeyCode::BTN_MIDDLE] {
        buttons.insert(b);
    }
    let mut axes = AttributeSet::<RelativeAxisCode>::new();
    for a in [
        RelativeAxisCode::REL_X,
        RelativeAxisCode::REL_Y,
        RelativeAxisCode::REL_WHEEL,
        RelativeAxisCode::REL_WHEEL_HI_RES,
    ] {
        axes.insert(a);
    }
    VirtualDevice::builder()
        .expect("open /dev/uinput — is this user in the `input` group?")
        .name(SOURCE)
        .with_keys(&buttons)
        .unwrap()
        .with_relative_axes(&axes)
        .unwrap()
        .build()
        .unwrap()
}

fn find(name: &str) -> Option<Device> {
    evdev::enumerate()
        .map(|(_, d)| d)
        .find(|d| d.name() == Some(name))
}

fn wait_for<T>(what: &str, secs: u64, mut f: impl FnMut() -> Option<T>) -> T {
    let deadline = Instant::now() + Duration::from_secs(secs);
    loop {
        if let Some(v) = f() {
            return v;
        }
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(100));
    }
}

#[test]
#[ignore = "needs /dev/uinput"]
fn one_detent_becomes_a_smooth_glide() {
    let tmp = std::env::temp_dir().join(format!("smooly-test-{}", std::process::id()));
    std::fs::create_dir_all(&tmp).unwrap();
    let cfg_path = tmp.join("config.toml");
    let mut cfg = std::fs::File::create(&cfg_path).unwrap();
    // Acceleration off so the distance is exactly one step, and only our synthetic
    // device is grabbed — the machine running this has a real mouse attached.
    write!(
        cfg,
        r#"
        [scroll]
        smoothness = "high"
        speed = "medium"
        accel = "off"
        [devices]
        include = ["{SOURCE}"]
        [shake]
        enabled = false
        "#
    )
    .unwrap();
    drop(cfg);

    let mut src = source_device();
    let _daemon = Daemon(
        Command::new(env!("CARGO_BIN_EXE_smoolyd"))
            .arg("--config")
            .arg(&cfg_path)
            // Keep the control socket out of the way of a real running daemon.
            .env("XDG_RUNTIME_DIR", &tmp)
            .env_remove("HYPRLAND_INSTANCE_SIGNATURE")
            .stdout(Stdio::null())
            .spawn()
            .expect("start smoolyd"),
    );

    let mut sink = wait_for("this daemon's virtual pointer", 10, || {
        new_node_named(SINK, &existing)
    });
    sink.set_nonblocking(true).unwrap();
    // The device supervisor rescans on a 2s timer; give it two rounds to grab ours.
    std::thread::sleep(Duration::from_secs(5));
    // Drain anything that arrived while we were waiting.
    while sink.fetch_events().map(|it| it.count()).unwrap_or(0) > 0 {}

    src.emit(&[
        InputEvent::new(EventType::RELATIVE.0, RelativeAxisCode::REL_WHEEL.0, 1),
        InputEvent::new(
            EventType::RELATIVE.0,
            RelativeAxisCode::REL_WHEEL_HI_RES.0,
            120,
        ),
    ])
    .unwrap();

    let mut emissions = Vec::new();
    let mut detents = 0;
    let deadline = Instant::now() + Duration::from_secs(2);
    while Instant::now() < deadline {
        if let Ok(events) = sink.fetch_events() {
            for ev in events {
                if ev.event_type() != EventType::RELATIVE {
                    continue;
                }
                match RelativeAxisCode(ev.code()) {
                    RelativeAxisCode::REL_WHEEL_HI_RES => emissions.push(ev.value()),
                    RelativeAxisCode::REL_WHEEL => detents += ev.value(),
                    _ => {}
                }
            }
        }
        if emissions.iter().sum::<i32>() >= STEP {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }

    let total: i32 = emissions.iter().sum();
    println!(
        "{} emissions, {total} units, {detents} legacy detents",
        emissions.len()
    );
    println!("first few: {:?}", &emissions[..emissions.len().min(12)]);

    assert!(
        emissions.len() >= 8,
        "one detent produced {} emissions — that is not a glide, it is a jump",
        emissions.len()
    );
    assert!(
        (STEP - 6..=STEP + 6).contains(&total),
        "expected ~{STEP} units of travel, got {total}"
    );
    assert!(
        emissions.iter().all(|&v| v > 0),
        "the glide must never reverse: {emissions:?}"
    );
    assert_eq!(
        detents, 1,
        "clients without hi-res support must still see one detent"
    );
    // The hybrid curve cruises, then decays: the tail must be slower than the start.
    let head: i32 = emissions[..3].iter().sum();
    let tail: i32 = emissions[emissions.len() - 3..].iter().sum();
    assert!(
        tail < head,
        "the drag tail must decelerate (head {head}, tail {tail})"
    );
}

#[test]
#[ignore = "needs /dev/uinput"]
fn motion_and_buttons_pass_straight_through() {
    let tmp = std::env::temp_dir().join(format!("smooly-pass-{}", std::process::id()));
    std::fs::create_dir_all(&tmp).unwrap();
    let cfg_path = tmp.join("config.toml");
    std::fs::write(
        &cfg_path,
        format!("[devices]\ninclude = [\"{SOURCE}\"]\n[shake]\nenabled = false\n"),
    )
    .unwrap();

    let mut src = source_device();
    let _daemon = Daemon(
        Command::new(env!("CARGO_BIN_EXE_smoolyd"))
            .arg("--config")
            .arg(&cfg_path)
            .env("XDG_RUNTIME_DIR", &tmp)
            .env_remove("HYPRLAND_INSTANCE_SIGNATURE")
            .stdout(Stdio::null())
            .spawn()
            .expect("start smoolyd"),
    );

    let mut sink = wait_for("this daemon's virtual pointer", 10, || {
        new_node_named(SINK, &existing)
    });
    sink.set_nonblocking(true).unwrap();
    std::thread::sleep(Duration::from_secs(5));
    while sink.fetch_events().map(|it| it.count()).unwrap_or(0) > 0 {}

    src.emit(&[
        InputEvent::new(EventType::RELATIVE.0, RelativeAxisCode::REL_X.0, 17),
        InputEvent::new(EventType::RELATIVE.0, RelativeAxisCode::REL_Y.0, -9),
        InputEvent::new(EventType::KEY.0, KeyCode::BTN_LEFT.0, 1),
    ])
    .unwrap();
    src.emit(&[InputEvent::new(EventType::KEY.0, KeyCode::BTN_LEFT.0, 0)])
        .unwrap();

    let (mut dx, mut dy, mut clicks) = (0, 0, 0);
    let deadline = Instant::now() + Duration::from_secs(2);
    while Instant::now() < deadline {
        if let Ok(events) = sink.fetch_events() {
            for ev in events {
                match ev.event_type() {
                    EventType::RELATIVE => match RelativeAxisCode(ev.code()) {
                        RelativeAxisCode::REL_X => dx += ev.value(),
                        RelativeAxisCode::REL_Y => dy += ev.value(),
                        _ => {}
                    },
                    EventType::KEY if KeyCode(ev.code()) == KeyCode::BTN_LEFT => {
                        clicks += ev.value()
                    }
                    _ => {}
                }
            }
        }
        if dx == 17 && clicks == 1 {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(
        (dx, dy),
        (17, -9),
        "pointer motion must be forwarded untouched"
    );
    assert_eq!(clicks, 1, "the primary button must reach the compositor");
}
