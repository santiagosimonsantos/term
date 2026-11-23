use std::path::Path;

use notify::{Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher as NotifyWatcher};
use term_core::Waker;

pub struct Watcher {
    _inner: Option<RecommendedWatcher>,
    error: Option<String>,
}

impl Watcher {
    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }
}

pub fn watch(dir: &Path, waker: Waker) -> Watcher {
    let mut watcher = match notify::recommended_watcher(move |res: notify::Result<Event>| {
        if let Ok(ev) = res
            && is_relevant(&ev)
        {
            waker.wake();
        }
    }) {
        Ok(w) => w,
        Err(e) => {
            return Watcher {
                _inner: None,
                error: Some(format!("watch init: {e}")),
            };
        }
    };

    if let Err(e) = watcher.watch(dir, RecursiveMode::Recursive) {
        return Watcher {
            _inner: None,
            error: Some(format!("watch {}: {e}", dir.display())),
        };
    }

    Watcher {
        _inner: Some(watcher),
        error: None,
    }
}

fn is_relevant(ev: &Event) -> bool {
    if matches!(ev.kind, EventKind::Access(_)) {
        return false;
    }
    // Some backends/renames omit paths; wake defensively in that case.
    ev.paths.is_empty()
        || ev
            .paths
            .iter()
            .any(|p| matches!(p.extension().and_then(|e| e.to_str()), Some("toml" | "lua")))
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use notify::event::{AccessKind, CreateKind, ModifyKind};

    use super::*;

    fn event(kind: EventKind, path: &str) -> Event {
        Event {
            kind,
            paths: vec![PathBuf::from(path)],
            attrs: Default::default(),
        }
    }

    #[test]
    fn relevance_accepts_toml_and_lua_only() {
        let modify = EventKind::Modify(ModifyKind::Any);
        let create = EventKind::Create(CreateKind::File);
        assert!(is_relevant(&event(modify, "/tmp/config.toml")));
        assert!(is_relevant(&event(modify, "/tmp/init.lua")));
        assert!(is_relevant(&event(create, "/tmp/init.lua")));
        assert!(!is_relevant(&event(modify, "/tmp/notes.txt")));
        assert!(!is_relevant(&event(
            EventKind::Access(AccessKind::Any),
            "/tmp/init.lua"
        )));
    }
}
