//! Reading and writing `config.toml` — without trampling it.
//!
//! The file is a document a human is expected to open, so edits go through
//! `toml_edit`: only the keys the user actually touched are rewritten, and every
//! comment, blank line and bit of ordering survives. Writes are atomic (temp file
//! plus rename) and debounced, so dragging a slider doesn't write two hundred times
//! or ever leave a half-written config on disk.

use anyhow::{Context, Result};
use gtk::glib;
use smooly_config::{Action, ButtonMap, Config, DragAction, ScrollAction};
use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use toml_edit::{value, Array, ArrayOfTables, DocumentMut, Item, Table};

const HEADER: &str = "\
# smooly — written by the settings app, and safe to edit by hand.
# `smoolyctl reload` (or saving here) applies changes without a restart.
";

pub struct Store {
    pub path: PathBuf,
    pub cfg: Config,
    doc: DocumentMut,
    /// Bumped on every edit; the debounce only writes when it is still the latest.
    generation: u64,
}

pub type Shared = Rc<RefCell<Store>>;

impl Store {
    pub fn load(path: PathBuf) -> Result<Shared> {
        let text = match std::fs::read_to_string(&path) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => HEADER.to_string(),
            Err(e) => return Err(e).with_context(|| format!("reading {}", path.display())),
        };
        let doc: DocumentMut = text
            .parse()
            .with_context(|| format!("parsing {}", path.display()))?;
        let cfg = Config::load(&path)?;
        Ok(Rc::new(RefCell::new(Store {
            path,
            cfg,
            doc,
            generation: 0,
        })))
    }

    fn table<'a>(doc: &'a mut DocumentMut, name: &str) -> &'a mut Table {
        let entry = doc.entry(name).or_insert_with(|| Item::Table(Table::new()));
        if !entry.is_table() {
            *entry = Item::Table(Table::new());
        }
        entry.as_table_mut().expect("just ensured it is a table")
    }

    pub fn set_str(&mut self, section: &str, key: &str, v: &str) {
        Self::table(&mut self.doc, section)[key] = value(v);
        self.generation += 1;
    }

    pub fn set_bool(&mut self, section: &str, key: &str, v: bool) {
        Self::table(&mut self.doc, section)[key] = value(v);
        self.generation += 1;
    }

    pub fn set_f64(&mut self, section: &str, key: &str, v: f64) {
        Self::table(&mut self.doc, section)[key] = value(v);
        self.generation += 1;
    }

    pub fn set_i64(&mut self, section: &str, key: &str, v: i64) {
        Self::table(&mut self.doc, section)[key] = value(v);
        self.generation += 1;
    }

    pub fn set_root_bool(&mut self, key: &str, v: bool) {
        self.doc[key] = value(v);
        self.generation += 1;
    }

    pub fn set_excludes(&mut self, classes: &[String]) {
        let mut arr = Array::new();
        for c in classes {
            arr.push(c.as_str());
        }
        arr.set_trailing_comma(false);
        Self::table(&mut self.doc, "exclude")["classes"] = value(arr);
        self.cfg.exclude.classes = classes.to_vec();
        self.generation += 1;
    }

    /// Rewrite every `[[button]]` block from the in-memory maps. Unlike the scalar
    /// setters this replaces the whole array, because a button's identity is its
    /// position and matching them up by hand would be guesswork.
    pub fn sync_buttons(&mut self) {
        let mut tables = ArrayOfTables::new();
        for m in &self.cfg.buttons {
            let mut t = Table::new();
            t["on"] = value(m.on.key());
            t["click"] = value(m.click.key());
            if !m.double.is_none() {
                t["double"] = value(m.double.key());
            }
            if !m.triple.is_none() {
                t["triple"] = value(m.triple.key());
            }
            if !m.hold.is_none() {
                t["hold"] = value(m.hold.key());
            }
            if m.scroll != ScrollAction::None {
                t["scroll"] = value(m.scroll.key());
            }
            if m.drag != DragAction::None {
                t["drag"] = value(m.drag.key());
            }
            if m.drag == DragAction::Gesture {
                let mut g = toml_edit::InlineTable::new();
                for (k, a) in [
                    ("up", &m.gestures.up),
                    ("down", &m.gestures.down),
                    ("left", &m.gestures.left),
                    ("right", &m.gestures.right),
                ] {
                    if !a.is_none() {
                        g.insert(k, a.key().into());
                    }
                }
                if !g.is_empty() {
                    t["gestures"] = value(g);
                }
            }
            tables.push(t);
        }
        if tables.is_empty() {
            self.doc.remove("button");
        } else {
            self.doc["button"] = Item::ArrayOfTables(tables);
        }
        self.generation += 1;
    }

    pub fn map_mut(&mut self, on: smooly_config::Button) -> &mut ButtonMap {
        if !self.cfg.buttons.iter().any(|m| m.on == on) {
            self.cfg.buttons.push(ButtonMap {
                on,
                click: Action::Default,
                ..Default::default()
            });
        }
        self.cfg
            .buttons
            .iter_mut()
            .find(|m| m.on == on)
            .expect("just inserted")
    }

    pub fn remove_map(&mut self, on: smooly_config::Button) {
        self.cfg.buttons.retain(|m| m.on != on);
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// Write the document out and tell the daemon. Atomic: a crash mid-write can
    /// never leave a truncated config, which would otherwise cost you your mouse
    /// settings on the next start.
    pub fn save(&self) -> Result<()> {
        if let Some(dir) = self.path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = self.path.with_extension("toml.tmp");
        std::fs::write(&tmp, self.doc.to_string())
            .with_context(|| format!("writing {}", tmp.display()))?;
        std::fs::rename(&tmp, &self.path)
            .with_context(|| format!("replacing {}", self.path.display()))?;
        crate::daemon::reload();
        Ok(())
    }
}

/// Save 250ms after the last edit, so a slider drag is one write instead of many.
pub fn save_soon(store: &Shared) {
    let at = store.borrow().generation();
    let store = store.clone();
    glib::timeout_add_local_once(std::time::Duration::from_millis(250), move || {
        let s = store.borrow();
        if s.generation() != at {
            return; // superseded by a later edit; that one will do the writing
        }
        if let Err(e) = s.save() {
            eprintln!("smooly: could not save {}: {e:#}", s.path.display());
        }
    });
}
