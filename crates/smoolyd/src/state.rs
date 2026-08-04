//! What every thread shares.

use crate::config::Config;
use crate::engine::Engine;
use crate::output::Output;
use anyhow::Result;
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::{Condvar, Mutex, RwLock};
use std::time::Duration;

/// Lets the input threads unpark the frame loop the instant there is something to
/// animate, so an idle daemon costs nothing instead of 120 wake-ups a second.
#[derive(Default)]
pub struct Waker {
    flag: Mutex<bool>,
    cv: Condvar,
}

impl Waker {
    pub fn wake(&self) {
        *self.flag.lock().unwrap() = true;
        self.cv.notify_one();
    }
    /// Block until woken or `timeout` elapses.
    pub fn park(&self, timeout: Duration) {
        let mut flag = self.flag.lock().unwrap();
        if !*flag {
            let (g, _) = self.cv.wait_timeout(flag, timeout).unwrap();
            flag = g;
        }
        *flag = false;
    }
}

pub struct Shared {
    pub cfg: RwLock<Config>,
    pub cfg_path: PathBuf,
    pub out: Mutex<Output>,
    pub eng: Mutex<Engine>,
    /// Modifier bitmask maintained by the keyboard readers (see `Mods::bit`).
    pub mods: AtomicU8,
    /// The focused window matches `[exclude]`.
    pub excluded: AtomicBool,
    pub paused: AtomicBool,
    pub focused: Mutex<String>,
    /// Names of the mice currently grabbed, for `smoolyctl devices`.
    pub grabbed: Mutex<Vec<String>>,
    /// Device nodes already owned by a reader thread.
    pub taken: Mutex<HashSet<PathBuf>>,
    pub waker: Waker,
}

impl Shared {
    pub fn new(cfg: Config, cfg_path: PathBuf, out: Output) -> Shared {
        Shared {
            cfg: RwLock::new(cfg),
            cfg_path,
            out: Mutex::new(out),
            eng: Mutex::new(Engine::default()),
            mods: AtomicU8::new(0),
            excluded: AtomicBool::new(false),
            paused: AtomicBool::new(false),
            focused: Mutex::new(String::new()),
            grabbed: Mutex::new(Vec::new()),
            taken: Mutex::new(HashSet::new()),
            waker: Waker::default(),
        }
    }

    /// Re-read the config file. A bad file leaves the running config untouched —
    /// a typo should not drop you to an unsmoothed mouse mid-sentence.
    pub fn reload(&self) -> Result<()> {
        let fresh = Config::load(&self.cfg_path)?;
        // Re-evaluate the exclusion against the window that is focused right now.
        let class = self.focused.lock().unwrap().clone();
        self.excluded
            .store(fresh.exclude.matches(&class), Ordering::Relaxed);
        *self.cfg.write().unwrap() = fresh;
        Ok(())
    }

    pub fn set_focus(&self, class: &str) {
        *self.focused.lock().unwrap() = class.to_string();
        let excluded = self.cfg.read().unwrap().exclude.matches(class);
        self.excluded.store(excluded, Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::thread;

    #[test]
    fn a_park_is_ended_by_a_wake() {
        let w = Arc::new(Waker::default());
        let w2 = w.clone();
        let t = thread::spawn(move || {
            let start = std::time::Instant::now();
            w2.park(Duration::from_secs(5));
            start.elapsed()
        });
        thread::sleep(Duration::from_millis(50));
        w.wake();
        let waited = t.join().unwrap();
        assert!(
            waited < Duration::from_secs(2),
            "park outlived its wake: {waited:?}"
        );
    }

    #[test]
    fn a_wake_before_the_park_is_not_lost() {
        let w = Waker::default();
        w.wake();
        let start = std::time::Instant::now();
        w.park(Duration::from_secs(5));
        assert!(
            start.elapsed() < Duration::from_secs(1),
            "a pending wake must not be dropped"
        );
    }
}
