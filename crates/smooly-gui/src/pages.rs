//! The four settings pages plus the status page.

use crate::daemon;
use crate::store::{save_soon, Shared};
use crate::ui;
use adw::prelude::*;
use gtk::glib;
use smooly_config::{
    Accel, Button, DragAction, HSpeed, ModAction, ScrollAction, ShakeEffect, Smoothness, Speed,
};
use std::cell::RefCell;
use std::rc::Rc;

/// Redraws the exclusion list; held behind an `Rc` so the rows it creates can call it.
type Rebuild = Rc<RefCell<Option<Box<dyn Fn()>>>>;

fn labels<T: Copy>(all: &'static [T], label: fn(T) -> &'static str) -> Vec<&'static str> {
    all.iter().map(|v| label(*v)).collect()
}

// ------------------------------------------------------------------ scrolling

pub fn scrolling(store: &Shared) -> adw::PreferencesPage {
    let page = adw::PreferencesPage::new();
    let cfg = store.borrow().cfg.scroll.clone();

    let feel = ui::group(
        "Feel",
        Some(
            "Smoothness sets how long a detent glides for. Every level ends on a real \
              drag curve rather than a timed animation — that tail is the whole point.",
        ),
    );
    feel.add(&ui::combo(
        "Smoothness",
        None,
        &labels(Smoothness::ALL, Smoothness::label),
        cfg.smoothness.position(),
        {
            let store = store.clone();
            move |i| {
                let v = Smoothness::from_position(i);
                let mut s = store.borrow_mut();
                s.cfg.scroll.smoothness = v;
                s.set_str("scroll", "smoothness", v.key());
                drop(s);
                save_soon(&store);
            }
        },
    ));
    feel.add(&ui::combo(
        "Distance per detent",
        Some("How far one click of the wheel travels"),
        &labels(Speed::ALL, Speed::label),
        cfg.speed.position(),
        {
            let store = store.clone();
            move |i| {
                let v = Speed::from_position(i);
                let mut s = store.borrow_mut();
                s.cfg.scroll.speed = v;
                s.set_str("scroll", "speed", v.key());
                drop(s);
                save_soon(&store);
            }
        },
    ));
    feel.add(&ui::combo(
        "Acceleration",
        Some("Builds with sustained fast scrolling, so a quick flick can't overshoot"),
        &labels(Accel::ALL, Accel::label),
        cfg.accel.position(),
        {
            let store = store.clone();
            move |i| {
                let v = Accel::from_position(i);
                let mut s = store.borrow_mut();
                s.cfg.scroll.accel = v;
                s.set_str("scroll", "accel", v.key());
                drop(s);
                save_soon(&store);
            }
        },
    ));
    page.add(&feel);

    let dir = ui::group("Direction", None);
    dir.add(&ui::switch(
        "Natural direction",
        Some("Content follows your fingers"),
        cfg.natural,
        {
            let store = store.clone();
            move |v| {
                let mut s = store.borrow_mut();
                s.cfg.scroll.natural = v;
                s.set_bool("scroll", "natural", v);
                drop(s);
                save_soon(&store);
            }
        },
    ));
    dir.add(&ui::switch(
        "Smooth the tilt wheel",
        Some("Sideways scrolling, if your mouse has it"),
        cfg.horizontal,
        {
            let store = store.clone();
            move |v| {
                let mut s = store.borrow_mut();
                s.cfg.scroll.horizontal = v;
                s.set_bool("scroll", "horizontal", v);
                drop(s);
                save_soon(&store);
            }
        },
    ));
    dir.add(&ui::switch(
        "Shift + wheel scrolls sideways",
        None,
        cfg.shift_horizontal,
        {
            let store = store.clone();
            move |v| {
                let mut s = store.borrow_mut();
                s.cfg.scroll.shift_horizontal = v;
                s.set_bool("scroll", "shift_horizontal", v);
                drop(s);
                save_soon(&store);
            }
        },
    ));
    dir.add(&ui::combo(
        "Sideways speed",
        Some("Horizontal tends to feel slow, so it gets its own multiplier"),
        &labels(HSpeed::ALL, HSpeed::label),
        cfg.horizontal_speed.position(),
        {
            let store = store.clone();
            move |i| {
                let v = HSpeed::from_position(i);
                let mut s = store.borrow_mut();
                s.cfg.scroll.horizontal_speed = v;
                s.set_str("scroll", "horizontal_speed", v.key());
                drop(s);
                save_soon(&store);
            }
        },
    ));
    page.add(&dir);

    let mods = ui::group(
        "Modifiers",
        Some(
            "On Native the detent passes through unsmoothed, because turning one \
              zoom step into a dozen is not an improvement.",
        ),
    );
    for (title, current, key) in [
        ("Ctrl + wheel", cfg.ctrl, "ctrl"),
        ("Alt + wheel", cfg.alt, "alt"),
    ] {
        mods.add(&ui::combo(
            title,
            None,
            &labels(ModAction::ALL, ModAction::label),
            current.position(),
            {
                let store = store.clone();
                move |i| {
                    let v = ModAction::from_position(i);
                    let mut s = store.borrow_mut();
                    if key == "ctrl" {
                        s.cfg.scroll.ctrl = v;
                    } else {
                        s.cfg.scroll.alt = v;
                    }
                    s.set_str("scroll", key, v.key());
                    drop(s);
                    save_soon(&store);
                }
            },
        ));
    }
    page.add(&mods);
    page
}

// -------------------------------------------------------------------- buttons

pub fn buttons(store: &Shared) -> adw::PreferencesPage {
    let page = adw::PreferencesPage::new();
    let intro = ui::group(
        "Buttons",
        Some(
            "The left and right buttons are deliberately not mappable — no setting \
              here can lock you out of your own desktop. A button whose only mapping \
              is a click fires on the press, not the release.",
        ),
    );
    page.add(&intro);

    for on in Button::ALL.iter().copied() {
        page.add(&one_button(store, on));
    }
    page
}

fn one_button(store: &Shared, on: Button) -> adw::PreferencesGroup {
    let existing = store.borrow().cfg.map_for(on).cloned();
    let mapped = existing.is_some();
    let map = existing.unwrap_or_default();

    let group = ui::group(on.label(), None);
    let expander = adw::ExpanderRow::new();
    expander.set_title("Remap this button");
    expander.set_subtitle("Off means the button keeps its normal meaning");
    expander.set_show_enable_switch(true);
    expander.set_enable_expansion(mapped);
    expander.connect_enable_expansion_notify({
        let store = store.clone();
        move |e| {
            let mut s = store.borrow_mut();
            if e.enables_expansion() {
                s.map_mut(on);
            } else {
                s.remove_map(on);
            }
            s.sync_buttons();
            drop(s);
            save_soon(&store);
        }
    });
    group.add(&expander);

    // Triggers. Each writes straight into the in-memory map, then the whole
    // `[[button]]` array is re-rendered — buttons are too interconnected to patch
    // key by key.
    let triggers = adw::PreferencesGroup::new();
    for (title, sub, current, setter) in [
        ("Click", None, map.click.clone(), 0usize),
        ("Double click", None, map.double.clone(), 1),
        ("Triple click", None, map.triple.clone(), 2),
        (
            "Hold",
            Some("Fires after a fifth of a second"),
            map.hold.clone(),
            3,
        ),
    ] {
        ui::action(&triggers, title, sub, &current, {
            let store = store.clone();
            move |a| {
                let mut s = store.borrow_mut();
                let m = s.map_mut(on);
                match setter {
                    0 => m.click = a,
                    1 => m.double = a,
                    2 => m.triple = a,
                    _ => m.hold = a,
                }
                s.sync_buttons();
                drop(s);
                save_soon(&store);
            }
        });
    }
    expander.add_row(&triggers);

    let held = adw::PreferencesGroup::new();
    held.add(&ui::combo(
        "Wheel while held",
        None,
        &labels(ScrollAction::ALL, ScrollAction::label),
        map.scroll.position(),
        {
            let store = store.clone();
            move |i| {
                let mut s = store.borrow_mut();
                s.map_mut(on).scroll = ScrollAction::from_position(i);
                s.sync_buttons();
                drop(s);
                save_soon(&store);
            }
        },
    ));

    // The four flick directions only mean anything when the drag action is Gesture.
    let gestures = ui::group("Flick directions", Some("A quick drag in one direction"));
    gestures.set_visible(map.drag == DragAction::Gesture);
    for (title, current, which) in [
        ("Up", map.gestures.up.clone(), 0usize),
        ("Down", map.gestures.down.clone(), 1),
        ("Left", map.gestures.left.clone(), 2),
        ("Right", map.gestures.right.clone(), 3),
    ] {
        ui::action(&gestures, title, None, &current, {
            let store = store.clone();
            move |a| {
                let mut s = store.borrow_mut();
                let g = &mut s.map_mut(on).gestures;
                match which {
                    0 => g.up = a,
                    1 => g.down = a,
                    2 => g.left = a,
                    _ => g.right = a,
                }
                s.sync_buttons();
                drop(s);
                save_soon(&store);
            }
        });
    }

    held.add(&ui::combo(
        "Drag while held",
        None,
        &labels(DragAction::ALL, DragAction::label),
        map.drag.position(),
        {
            let store = store.clone();
            let gestures = gestures.clone();
            move |i| {
                let v = DragAction::from_position(i);
                gestures.set_visible(v == DragAction::Gesture);
                let mut s = store.borrow_mut();
                s.map_mut(on).drag = v;
                s.sync_buttons();
                drop(s);
                save_soon(&store);
            }
        },
    ));
    expander.add_row(&held);
    expander.add_row(&gestures);
    group
}

// ---------------------------------------------------------------------- shake

pub fn shake(store: &Shared) -> adw::PreferencesPage {
    let page = adw::PreferencesPage::new();
    let cfg = store.borrow().cfg.shake.clone();

    let g = ui::group(
        "Shake to locate",
        Some(
            "Wiggle the mouse and the pointer lights up. macOS grows the cursor \
              itself; no Wayland client is allowed to, so this does the same job with \
              an overlay.",
        ),
    );
    g.add(&ui::switch("Enabled", None, cfg.enabled, {
        let store = store.clone();
        move |v| {
            let mut s = store.borrow_mut();
            s.cfg.shake.enabled = v;
            s.set_bool("shake", "enabled", v);
            drop(s);
            save_soon(&store);
        }
    }));
    g.add(&ui::combo(
        "Effect",
        None,
        &labels(ShakeEffect::ALL, ShakeEffect::label),
        cfg.effect.position(),
        {
            let store = store.clone();
            move |i| {
                let v = ShakeEffect::from_position(i);
                let mut s = store.borrow_mut();
                s.cfg.shake.effect = v;
                s.set_str("shake", "effect", v.key());
                drop(s);
                save_soon(&store);
            }
        },
    ));
    g.add(&ui::button_row(
        "Try it",
        "Plays the effect once, right now — the surest way to tell whether your \
         compositor allows the overlay",
        "Play",
        || {
            let _ = std::process::Command::new("smoolyd")
                .arg("--try-shake")
                .spawn()
                .or_else(|_| {
                    std::process::Command::new(crate::sibling_binary("smoolyd"))
                        .arg("--try-shake")
                        .spawn()
                });
        },
    ));
    page.add(&g);

    let tuning = ui::group("Tuning", None);
    tuning.add(&ui::spin(
        "Size",
        Some("How much bigger the highlight gets"),
        (1.0, 8.0),
        0.1,
        1,
        cfg.factor,
        {
            let store = store.clone();
            move |v| {
                let mut s = store.borrow_mut();
                s.cfg.shake.factor = v;
                s.set_f64("shake", "factor", v);
                drop(s);
                save_soon(&store);
            }
        },
    ));
    tuning.add(&ui::spin(
        "Flicks needed",
        Some("Direction changes before it triggers"),
        (2.0, 8.0),
        1.0,
        0,
        cfg.min_reversals as f64,
        {
            let store = store.clone();
            move |v| {
                let mut s = store.borrow_mut();
                s.cfg.shake.min_reversals = v as usize;
                s.set_i64("shake", "min_reversals", v as i64);
                drop(s);
                save_soon(&store);
            }
        },
    ));
    tuning.add(&ui::spin(
        "Stays lit for",
        Some("Milliseconds after the last wiggle"),
        (200.0, 3000.0),
        100.0,
        0,
        cfg.hold_ms as f64,
        {
            let store = store.clone();
            move |v| {
                let mut s = store.borrow_mut();
                s.cfg.shake.hold_ms = v as u64;
                s.set_i64("shake", "hold_ms", v as i64);
                drop(s);
                save_soon(&store);
            }
        },
    ));
    page.add(&tuning);
    page
}

// ----------------------------------------------------------------------- apps

pub fn apps(store: &Shared) -> adw::PreferencesPage {
    let page = adw::PreferencesPage::new();
    let list = ui::group(
        "Leave these apps alone",
        Some(
            "No smoothing and no remaps while one of these is focused. Games and \
              anything with its own raw-input handling want the untouched hardware \
              wheel. A trailing * matches a prefix.",
        ),
    );
    page.add(&list);

    let rows: Rc<RefCell<Vec<adw::ActionRow>>> = Rc::new(RefCell::new(Vec::new()));
    // Self-referential by nature: deleting a row has to redraw the list it lives in.
    let rebuild: Rebuild = Rc::new(RefCell::new(None));

    {
        let list = list.clone();
        let rows = rows.clone();
        let store = store.clone();
        let rebuild_ref = rebuild.clone();
        *rebuild.borrow_mut() = Some(Box::new(move || {
            for r in rows.borrow_mut().drain(..) {
                list.remove(&r);
            }
            let classes = store.borrow().cfg.exclude.classes.clone();
            for class in classes {
                let row = adw::ActionRow::new();
                row.set_title(&glib_escape(&class));
                let del = gtk::Button::from_icon_name("user-trash-symbolic");
                del.set_valign(gtk::Align::Center);
                del.add_css_class("flat");
                del.connect_clicked({
                    let store = store.clone();
                    let class = class.clone();
                    let rebuild_ref = rebuild_ref.clone();
                    move |_| {
                        let mut keep = store.borrow().cfg.exclude.classes.clone();
                        keep.retain(|c| c != &class);
                        store.borrow_mut().set_excludes(&keep);
                        save_soon(&store);
                        if let Some(f) = rebuild_ref.borrow().as_ref() {
                            f();
                        }
                    }
                });
                row.add_suffix(&del);
                list.add(&row);
                rows.borrow_mut().push(row);
            }
        }));
    }
    if let Some(f) = rebuild.borrow().as_ref() {
        f();
    }

    let add = ui::group("Add one", None);
    let entry = adw::EntryRow::new();
    entry.set_title("Window class");
    entry.set_show_apply_button(true);
    entry.connect_apply({
        let store = store.clone();
        let rebuild = rebuild.clone();
        move |e| {
            let text = e.text().trim().to_string();
            if text.is_empty() {
                return;
            }
            let mut keep = store.borrow().cfg.exclude.classes.clone();
            if !keep.contains(&text) {
                keep.push(text);
                store.borrow_mut().set_excludes(&keep);
                save_soon(&store);
            }
            e.set_text("");
            if let Some(f) = rebuild.borrow().as_ref() {
                f();
            }
        }
    });
    add.add(&entry);

    // Picking from what is actually open beats remembering how Hyprland spells it.
    let open = daemon::open_window_classes();
    if !open.is_empty() {
        let refs: Vec<&str> = open.iter().map(String::as_str).collect();
        let chosen = Rc::new(RefCell::new(open.first().cloned().unwrap_or_default()));
        let picker = ui::combo("Currently open", None, &refs, 0, {
            let open = open.clone();
            let chosen = chosen.clone();
            move |i| {
                if let Some(c) = open.get(i as usize) {
                    *chosen.borrow_mut() = c.clone();
                }
            }
        });
        let btn = gtk::Button::with_label("Add");
        btn.set_valign(gtk::Align::Center);
        btn.add_css_class("flat");
        btn.connect_clicked({
            let store = store.clone();
            let rebuild = rebuild.clone();
            let chosen = chosen.clone();
            move |_| {
                let c = chosen.borrow().clone();
                let mut keep = store.borrow().cfg.exclude.classes.clone();
                if !c.is_empty() && !keep.contains(&c) {
                    keep.push(c);
                    store.borrow_mut().set_excludes(&keep);
                    save_soon(&store);
                }
                if let Some(f) = rebuild.borrow().as_ref() {
                    f();
                }
            }
        });
        picker.add_suffix(&btn);
        add.add(&picker);
    }
    page.add(&add);
    page
}

/// Pango markup is on for row titles, so a class containing `&` would break it.
fn glib_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

// --------------------------------------------------------------------- status

pub fn status(store: &Shared) -> adw::PreferencesPage {
    let page = adw::PreferencesPage::new();

    let g = ui::group("Daemon", None);
    g.add(&ui::switch(
        "Enabled",
        Some(
            "The master switch, remembered across restarts. Pausing from the header \
              bar is the temporary version.",
        ),
        store.borrow().cfg.enabled,
        {
            let store = store.clone();
            move |v| {
                let mut s = store.borrow_mut();
                s.cfg.enabled = v;
                s.set_root_bool("enabled", v);
                drop(s);
                save_soon(&store);
            }
        },
    ));
    let state_row = adw::ActionRow::new();
    state_row.set_title("Checking…");
    let dot = gtk::Image::from_icon_name("media-playback-start-symbolic");
    state_row.add_prefix(&dot);
    g.add(&state_row);

    let devices_row = adw::ActionRow::new();
    devices_row.set_title("Mice");
    devices_row.set_subtitle("—");
    devices_row.set_subtitle_lines(0);
    g.add(&devices_row);
    page.add(&g);

    // Poll rather than subscribe: the daemon can come and go under us, and two
    // seconds is well inside "did it notice yet?" for a status panel.
    let tick = {
        let state_row = state_row.clone();
        let devices_row = devices_row.clone();
        let dot = dot.clone();
        move || {
            let state = daemon::State::read();
            state_row.set_title(state.title());
            state_row.set_subtitle(state.subtitle());
            dot.set_icon_name(Some(match state {
                daemon::State::Running => "media-playback-start-symbolic",
                daemon::State::Paused => "media-playback-pause-symbolic",
                _ => "dialog-warning-symbolic",
            }));
            let devices = daemon::devices();
            devices_row.set_subtitle(&if devices.is_empty() {
                "none grabbed".to_string()
            } else {
                devices.join("\n")
            });
        }
    };
    tick();
    glib::timeout_add_seconds_local(2, {
        let tick = tick.clone();
        move || {
            tick();
            glib::ControlFlow::Continue
        }
    });

    let file = ui::group("Config", None);
    let path_row = adw::ActionRow::new();
    path_row.set_title("File");
    path_row.set_subtitle(&store.borrow().path.display().to_string());
    path_row.set_subtitle_selectable(true);
    file.add(&path_row);
    file.add(&ui::button_row(
        "Reload from disk",
        "If you edited the file by hand while this was open",
        "Reload",
        daemon::reload,
    ));
    page.add(&file);

    let about = ui::group("About", None);
    let ver = adw::ActionRow::new();
    ver.set_title("smooly");
    ver.set_subtitle(&format!(
        "{} · momentum scrolling and mouse gestures for Hyprland",
        env!("CARGO_PKG_VERSION")
    ));
    about.add(&ver);
    page.add(&about);
    page
}
