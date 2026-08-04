//! Row builders.
//!
//! Every setting in this app is one of four shapes, so they are built once here
//! rather than assembled by hand forty times. The action row is the interesting
//! one: a dropdown of the sixteen things a button can do, plus a text field that
//! only appears when you pick "Custom…", so the common case stays a single click
//! and the escape hatch is still there.

use adw::prelude::*;
use smooly_config::Action;

pub fn combo(
    title: &str,
    subtitle: Option<&str>,
    labels: &[&str],
    selected: u32,
    on_change: impl Fn(u32) + 'static,
) -> adw::ComboRow {
    let row = adw::ComboRow::new();
    row.set_title(title);
    if let Some(s) = subtitle {
        row.set_subtitle(s);
    }
    row.set_model(Some(&gtk::StringList::new(labels)));
    row.set_selected(selected);
    row.connect_selected_notify(move |r| on_change(r.selected()));
    row
}

pub fn switch(
    title: &str,
    subtitle: Option<&str>,
    active: bool,
    on_change: impl Fn(bool) + 'static,
) -> adw::SwitchRow {
    let row = adw::SwitchRow::new();
    row.set_title(title);
    if let Some(s) = subtitle {
        row.set_subtitle(s);
    }
    row.set_active(active);
    row.connect_active_notify(move |r| on_change(r.is_active()));
    row
}

pub fn spin(
    title: &str,
    subtitle: Option<&str>,
    range: (f64, f64),
    step: f64,
    digits: u32,
    value: f64,
    on_change: impl Fn(f64) + 'static,
) -> adw::SpinRow {
    let row = adw::SpinRow::with_range(range.0, range.1, step);
    row.set_title(title);
    if let Some(s) = subtitle {
        row.set_subtitle(s);
    }
    row.set_digits(digits);
    row.set_value(value);
    row.connect_value_notify(move |r| on_change(r.value()));
    row
}

/// A dropdown plus a revealed-on-demand text field for `keys:` / `text:` / `exec:`.
/// Both are added to `group`; the caller only sees finished [`Action`]s.
pub fn action(
    group: &adw::PreferencesGroup,
    title: &str,
    subtitle: Option<&str>,
    current: &Action,
    on_change: impl Fn(Action) + 'static + Clone,
) {
    let labels = Action::labels();
    let entry = adw::EntryRow::new();
    entry.set_title("Custom action");
    entry.set_text(&if current.is_custom() {
        current.key()
    } else {
        String::new()
    });
    entry.set_visible(current.is_custom());
    entry.set_show_apply_button(false);
    entry.set_tooltip_text(Some(
        "keys:CTRL+SHIFT+T   ·   text:some literal string   ·   exec:any shell command",
    ));

    let row = {
        let entry = entry.clone();
        let on_change = on_change.clone();
        combo(title, subtitle, &labels, current.position(), move |i| {
            match Action::from_position(i) {
                Some(a) => {
                    entry.set_visible(false);
                    on_change(a);
                }
                None => {
                    // "Custom…" — reveal the field and take whatever is already in it.
                    entry.set_visible(true);
                    entry.grab_focus();
                    if let Ok(a) = entry.text().parse::<Action>() {
                        on_change(a);
                    }
                }
            }
        })
    };

    {
        let on_change = on_change.clone();
        entry.connect_changed(move |e| {
            let text = e.text();
            match text.parse::<Action>() {
                // A bare name that happens to parse would silently disagree with the
                // dropdown above, so only prefixed forms count as custom.
                Ok(a) if a.is_custom() => {
                    e.remove_css_class("error");
                    on_change(a);
                }
                _ if text.is_empty() => {
                    e.remove_css_class("error");
                }
                _ => e.add_css_class("error"),
            }
        });
    }

    group.add(&row);
    group.add(&entry);
}

pub fn group(title: &str, description: Option<&str>) -> adw::PreferencesGroup {
    let g = adw::PreferencesGroup::new();
    g.set_title(title);
    if let Some(d) = description {
        g.set_description(Some(d));
    }
    g
}

/// A row whose only job is to run something when you click it.
pub fn button_row(
    title: &str,
    subtitle: &str,
    label: &str,
    on_click: impl Fn() + 'static,
) -> adw::ActionRow {
    let row = adw::ActionRow::new();
    row.set_title(title);
    row.set_subtitle(subtitle);
    let b = gtk::Button::with_label(label);
    b.set_valign(gtk::Align::Center);
    b.add_css_class("flat");
    b.connect_clicked(move |_| on_click());
    row.add_suffix(&b);
    row.set_activatable_widget(Some(&b));
    row
}
