//! smooly — the settings app.
//!
//! It edits `~/.config/smooly/config.toml` and asks the daemon to re-read it. That
//! is the whole architecture: the file stays the single source of truth, so nothing
//! here can disagree with what `smoolyctl` reports or with what you typed by hand.

mod daemon;
mod pages;
mod store;
mod ui;

use adw::prelude::*;
use gtk::glib;

const APP_ID: &str = "com.broisnischal.Smooly";

fn main() -> glib::ExitCode {
    let app = adw::Application::builder().application_id(APP_ID).build();
    app.connect_startup(|_| apply_omarchy_accent());
    app.connect_activate(build_window);
    // Nothing here takes arguments; the config path comes from smooly-config.
    app.run_with_args::<&str>(&[])
}

/// Path to a sibling binary, so a checkout that has not been installed still works.
pub fn sibling_binary(name: &str) -> std::path::PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.join(name)))
        .unwrap_or_else(|| name.into())
}

/// Omarchy themes publish their palette as a small TOML file. Reading the accent
/// from it means the app changes colour with the rest of the desktop instead of
/// sitting there in stock blue.
fn apply_omarchy_accent() {
    let Some(home) = std::env::var_os("HOME") else {
        return;
    };
    let path = std::path::Path::new(&home).join(".config/omarchy/current/theme/colors.toml");
    let Ok(text) = std::fs::read_to_string(path) else {
        return;
    };
    let Some(accent) = text
        .lines()
        .find_map(|l| l.trim().strip_prefix("accent"))
        .and_then(|rest| rest.split('"').nth(1))
    else {
        return;
    };
    if !accent.starts_with('#') || !(4..=9).contains(&accent.len()) {
        return;
    }
    let css = gtk::CssProvider::new();
    css.load_from_string(&format!(
        ":root {{ --accent-bg-color: {accent}; --accent-color: {accent}; }}"
    ));
    if let Some(display) = gtk::gdk::Display::default() {
        gtk::style_context_add_provider_for_display(
            &display,
            &css,
            gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
        );
    }
}

fn build_window(app: &adw::Application) {
    let path = smooly_config::default_path();
    let store = match store::Store::load(path.clone()) {
        Ok(s) => s,
        Err(e) => return show_broken_config(app, &path, &e),
    };

    let stack = adw::ViewStack::new();
    stack.add_titled_with_icon(
        &pages::scrolling(&store),
        Some("scroll"),
        "Scrolling",
        "go-down-symbolic",
    );
    stack.add_titled_with_icon(
        &pages::buttons(&store),
        Some("buttons"),
        "Buttons",
        "input-mouse-symbolic",
    );
    stack.add_titled_with_icon(
        &pages::shake(&store),
        Some("shake"),
        "Shake",
        "weather-clear-symbolic",
    );
    stack.add_titled_with_icon(
        &pages::apps(&store),
        Some("apps"),
        "Apps",
        "application-x-executable-symbolic",
    );
    stack.add_titled_with_icon(
        &pages::status(&store),
        Some("status"),
        "Status",
        "help-about-symbolic",
    );

    let header = adw::HeaderBar::new();
    let switcher = adw::ViewSwitcher::new();
    switcher.set_stack(Some(&stack));
    switcher.set_policy(adw::ViewSwitcherPolicy::Wide);
    header.set_title_widget(Some(&switcher));

    // One control belongs on every page: stop touching my mouse.
    let pause = gtk::ToggleButton::new();
    pause.set_icon_name("media-playback-pause-symbolic");
    pause.set_tooltip_text(Some("Pause — input passes through untouched"));
    pause.set_active(daemon::State::read() == daemon::State::Paused);
    pause.connect_toggled(|b| daemon::set_paused(b.is_active()));
    header.pack_end(&pause);
    // Stay honest if the daemon is paused or restarted from somewhere else.
    glib::timeout_add_seconds_local(2, {
        let pause = pause.clone();
        move || {
            let paused = daemon::State::read() == daemon::State::Paused;
            if pause.is_active() != paused {
                pause.set_active(paused);
            }
            glib::ControlFlow::Continue
        }
    });

    let bar = adw::ViewSwitcherBar::new();
    bar.set_stack(Some(&stack));

    let toolbar = adw::ToolbarView::new();
    toolbar.add_top_bar(&header);
    toolbar.set_content(Some(&stack));
    toolbar.add_bottom_bar(&bar);

    let window = adw::ApplicationWindow::builder()
        .application(app)
        .title("smooly")
        .default_width(760)
        .default_height(820)
        .content(&toolbar)
        .build();

    // Below this width the top switcher does not fit; hand over to the bottom bar.
    let breakpoint = adw::Breakpoint::new(adw::BreakpointCondition::new_length(
        adw::BreakpointConditionLengthType::MaxWidth,
        620.0,
        adw::LengthUnit::Px,
    ));
    breakpoint.add_setter(&bar, "reveal", Some(&true.to_value()));
    // `None` has to arrive as a typed GValue, not an absent one.
    breakpoint.add_setter(
        &header,
        "title-widget",
        Some(&None::<gtk::Widget>.to_value()),
    );
    window.add_breakpoint(breakpoint);

    window.present();
}

/// A config the daemon would reject should say so plainly, rather than open showing
/// defaults that are not what is actually running.
fn show_broken_config(app: &adw::Application, path: &std::path::Path, err: &anyhow::Error) {
    let page = adw::StatusPage::new();
    page.set_icon_name(Some("dialog-warning-symbolic"));
    page.set_title("That config file has a problem");
    page.set_description(Some(&format!("{}\n\n{err:#}", path.display())));

    let toolbar = adw::ToolbarView::new();
    toolbar.add_top_bar(&adw::HeaderBar::new());
    toolbar.set_content(Some(&page));

    adw::ApplicationWindow::builder()
        .application(app)
        .title("smooly")
        .default_width(560)
        .default_height(420)
        .content(&toolbar)
        .build()
        .present();
}
