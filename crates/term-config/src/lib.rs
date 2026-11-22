mod config;
mod theme;
mod watch;

use std::collections::HashMap;
use std::path::Path;

use term_core::ThemeValue;

pub use config::{
    Config, CursorConfig, CursorStyle, Decorations, FontConfig, LayoutConfig, ThemeChoice,
    WindowConfig, ZoneConfig,
};
pub use watch::{Watcher, watch};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Loaded {
    pub config: Config,
    pub theme_values: HashMap<String, ThemeValue>,
    pub errors: Vec<String>,
}

impl Loaded {
    pub fn reload(&self, dir: &Path) -> Loaded {
        self.reload_for(dir, true)
    }

    pub fn reload_for(&self, dir: &Path, dark_mode: bool) -> Loaded {
        load_inner(dir, dark_mode, Some(self))
    }
}

pub fn load(dir: &Path) -> Loaded {
    load_for(dir, true)
}

pub fn load_for(dir: &Path, dark_mode: bool) -> Loaded {
    load_inner(dir, dark_mode, None)
}

pub fn load_theme(dir: &Path, name: &str) -> (HashMap<String, ThemeValue>, Vec<String>) {
    let mut errors = Vec::new();
    let values = theme::load_theme_values(dir, name, None, &mut errors);
    (values, errors)
}

fn load_inner(dir: &Path, dark_mode: bool, prev: Option<&Loaded>) -> Loaded {
    let mut errors = Vec::new();
    let config = config::load_config(dir, prev.map(|p| &p.config), &mut errors);
    let theme_name = config.theme.resolve(dark_mode);
    let theme_values =
        theme::load_theme_values(dir, theme_name, prev.map(|p| &p.theme_values), &mut errors);
    Loaded {
        config,
        theme_values,
        errors,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::sync::mpsc;
    use std::time::{Duration, Instant};
    use term_core::{Color, Command, Key, KeyChord, Mods, Theme, TokenDecl, Waker};

    struct TempDir(std::path::PathBuf);

    impl TempDir {
        fn new(tag: &str) -> Self {
            static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
            let n = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let dir = std::env::temp_dir()
                .join(format!("term-config-test-{tag}-{}-{n}", std::process::id()));
            fs::create_dir_all(dir.join("themes")).unwrap();
            Self(dir)
        }

        fn write(&self, rel: &str, content: &str) {
            let p = self.0.join(rel);
            if let Some(parent) = p.parent() {
                fs::create_dir_all(parent).unwrap();
            }
            fs::write(p, content).unwrap();
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn loads_full_config_and_theme_from_arch_example() {
        let dir = TempDir::new("full");
        dir.write(
            "config.toml",
            r##"
theme = "nocturno"
font = { family = "JetBrains Mono", size = 13.5, line_height = 1.15 }
window = { padding = 8, opacity = 0.97, blur = true, decorations = "minimal" }
cursor = { style = "block", blink = false }

[layout]
left   = { component = "sidebar", width = 260, visible = true }
bottom = { component = "statusbar", visible = true }
center = "tabs(shell)"

[keys]
"cmd+b"       = "layout.toggle sidebar"
"cmd+d"       = "pane.split right"
"cmd+shift+a" = "agents.next-waiting"

[modules.video]
enabled = false
"##,
        );

        let loaded = load(&dir.0);
        assert!(loaded.errors.is_empty(), "errors: {:?}", loaded.errors);
        assert_eq!(loaded.config.theme, ThemeChoice::Fixed("nocturno".into()));
        assert_eq!(loaded.config.font.size, 13.5);
        assert_eq!(loaded.config.window.padding, 8.0);
        assert_eq!(loaded.config.window.decorations, Decorations::Minimal);
        assert_eq!(loaded.config.cursor.style, CursorStyle::Block);
        assert_eq!(
            loaded.config.layout.left.as_ref().unwrap().extent(),
            Some(260.0)
        );
        assert_eq!(loaded.config.keys.len(), 3);
        assert!(loaded.config.keys.contains(&(
            KeyChord {
                mods: Mods::SUPER | Mods::SHIFT,
                key: Key::Char('a')
            },
            Command::parse("agents.next-waiting").unwrap()
        )));
        assert_eq!(loaded.config.module("video")["enabled"], false);
        assert_eq!(loaded.config.module("missing"), &serde_json::Value::Null);
        assert_eq!(
            loaded.theme_values.get("terminal.ansi.3"),
            Some(&ThemeValue::Color(Color::from_hex("#e5c07b").unwrap()))
        );
        assert_eq!(
            loaded.theme_values.get("ui.sidebar.opacity"),
            Some(&ThemeValue::Number(1.0))
        );
    }

    #[test]
    fn theme_inheritance_overrides_two_tokens_and_keeps_base() {
        let dir = TempDir::new("inherit");
        dir.write(
            "themes/base.toml",
            include_str!("../../../themes/base.toml"),
        );
        dir.write(
            "themes/nocturno.toml",
            r##"
extends = "base"

[terminal]
background = "#101015"

[ui]
border = { focus = "#ff00aa" }
"##,
        );
        dir.write("config.toml", "theme = \"nocturno\"\n");

        let loaded = load(&dir.0);
        assert!(loaded.errors.is_empty(), "errors: {:?}", loaded.errors);
        assert_eq!(
            loaded.theme_values.get("terminal.background"),
            Some(&ThemeValue::Color(Color::from_hex("#101015").unwrap()))
        );
        assert_eq!(
            loaded.theme_values.get("ui.border.focus"),
            Some(&ThemeValue::Color(Color::from_hex("#ff00aa").unwrap()))
        );
        assert_eq!(
            loaded.theme_values.get("terminal.foreground"),
            Some(&ThemeValue::Color(Color::from_hex("#cccccc").unwrap()))
        );
        assert_eq!(
            loaded.theme_values.get("terminal.ansi.3"),
            Some(&ThemeValue::Color(Color::from_hex("#cc9933").unwrap()))
        );
    }

    #[test]
    fn incomplete_theme_reports_error_and_fills_gaps() {
        let dir = TempDir::new("incomplete");
        dir.write(
            "themes/partial.toml",
            r##"
[terminal]
background = "#121212"
"##,
        );
        dir.write("config.toml", "theme = \"partial\"\n");

        let loaded = load(&dir.0);
        assert!(!loaded.errors.is_empty());
        assert_eq!(
            loaded.theme_values.get("terminal.background"),
            Some(&ThemeValue::Color(Color::from_hex("#121212").unwrap()))
        );
        let theme = Theme::new(
            loaded.theme_values,
            &[
                TokenDecl {
                    name: "terminal.background",
                    fallback: None,
                },
                TokenDecl {
                    name: "terminal.foreground",
                    fallback: None,
                },
                TokenDecl {
                    name: "ui.sidebar.bg",
                    fallback: None,
                },
            ],
        );
        assert_ne!(theme.color("terminal.foreground"), Color::TRANSPARENT);
        assert_ne!(theme.color("ui.sidebar.bg"), Color::TRANSPARENT);
    }

    #[test]
    fn syntax_errors_in_config_and_theme_do_not_panic_and_keep_last_valid() {
        let dir = TempDir::new("syntax");
        dir.write(
            "config.toml",
            "theme = \"papel\"\nwindow = { padding = 12 }\n",
        );
        let valid = load(&dir.0);
        assert!(valid.errors.is_empty());
        assert_eq!(valid.config.window.padding, 12.0);

        dir.write("config.toml", "window = [broken");
        let reloaded = valid.reload(&dir.0);
        assert!(!reloaded.errors.is_empty());
        assert_eq!(reloaded.config.window.padding, 12.0);
        assert_eq!(
            reloaded.theme_values.get("terminal.background"),
            Some(&ThemeValue::Color(Color::from_hex("#faf8f5").unwrap()))
        );

        dir.write("config.toml", "theme = \"bad\"\n");
        dir.write("themes/bad.toml", "[terminal\nbackground = #111");
        let bad_theme = valid.reload(&dir.0);
        assert!(!bad_theme.errors.is_empty());
        assert_eq!(
            bad_theme.theme_values.get("terminal.background"),
            Some(&ThemeValue::Color(Color::from_hex("#faf8f5").unwrap()))
        );
    }

    #[test]
    fn extends_cycle_returns_error_without_looping() {
        let dir = TempDir::new("cycle");
        dir.write("themes/a.toml", "extends = \"b\"\n");
        dir.write("themes/b.toml", "extends = \"a\"\n");
        dir.write("config.toml", "theme = \"a\"\n");

        let loaded = load(&dir.0);
        assert!(loaded.errors.iter().any(|e| e.contains("cycle")));
        assert!(loaded.theme_values.contains_key("terminal.background"));
    }

    #[test]
    fn auto_theme_selects_light_or_dark() {
        let dir = TempDir::new("auto");
        dir.write(
            "config.toml",
            "theme = { light = \"papel\", dark = \"nocturno\" }\n",
        );

        let dark = load_for(&dir.0, true);
        let light = load_for(&dir.0, false);
        assert!(dark.errors.is_empty());
        assert!(light.errors.is_empty());
        assert_eq!(
            dark.theme_values.get("terminal.background"),
            Some(&ThemeValue::Color(Color::from_hex("#0d0d0f").unwrap()))
        );
        assert_eq!(
            light.theme_values.get("terminal.background"),
            Some(&ThemeValue::Color(Color::from_hex("#faf8f5").unwrap()))
        );
    }

    #[test]
    fn partial_invalid_fields_fall_back_without_discarding_valid_sections() {
        let dir = TempDir::new("partial-cfg");
        dir.write(
            "config.toml",
            r#"
font = { family = "Fira Code", size = 14 }
window = { opacity = 2.5, padding = -4 }

[keys]
"cmd+b" = "layout.toggle sidebar"
"hyper+x" = "layout.toggle sidebar"
"cmd+d" = "badcmd"
"#,
        );

        let loaded = load(&dir.0);
        assert_eq!(loaded.errors.len(), 4);
        assert_eq!(loaded.config.font.family, "Fira Code");
        assert_eq!(loaded.config.font.size, 14.0);
        assert_eq!(loaded.config.window.opacity, 0.97);
        assert_eq!(loaded.config.window.padding, 8.0);
        assert_eq!(loaded.config.keys.len(), 1);
    }

    #[test]
    fn reload_keeps_previous_valid_key_when_entry_is_invalid() {
        let dir = TempDir::new("reload-keys");
        dir.write(
            "config.toml",
            r#"
[keys]
"cmd+b" = "layout.toggle sidebar"
"cmd+d" = "pane.split right"
"#,
        );
        let valid = load(&dir.0);
        assert!(valid.errors.is_empty());

        dir.write(
            "config.toml",
            r#"
[keys]
"cmd+b" = "badcmd"
"cmd+d" = "pane.close"
"cmd+k" = "shell.new"
"#,
        );
        let reloaded = valid.reload(&dir.0);
        assert_eq!(reloaded.errors.len(), 1);
        assert!(reloaded.config.keys.contains(&(
            KeyChord::parse("cmd+b").unwrap(),
            Command::parse("layout.toggle sidebar").unwrap()
        )));
        assert!(reloaded.config.keys.contains(&(
            KeyChord::parse("cmd+d").unwrap(),
            Command::parse("pane.close").unwrap()
        )));
        assert!(reloaded.config.keys.contains(&(
            KeyChord::parse("cmd+k").unwrap(),
            Command::parse("shell.new").unwrap()
        )));
    }

    #[test]
    fn reload_keeps_previous_token_when_single_token_is_invalid() {
        let dir = TempDir::new("reload-theme-token");
        dir.write("config.toml", "theme = \"custom\"\n");
        dir.write(
            "themes/custom.toml",
            r##"
extends = "base"

[terminal]
background = "#123456"
foreground = "#abcdef"
"##,
        );
        let valid = load(&dir.0);
        assert!(valid.errors.is_empty());

        dir.write(
            "themes/custom.toml",
            r##"
extends = "base"

[terminal]
background = "not-a-color"
foreground = "#fedcba"
"##,
        );
        let reloaded = valid.reload(&dir.0);
        assert_eq!(reloaded.errors.len(), 1);
        assert_eq!(
            reloaded.theme_values.get("terminal.background"),
            Some(&ThemeValue::Color(Color::from_hex("#123456").unwrap()))
        );
        assert_eq!(
            reloaded.theme_values.get("terminal.foreground"),
            Some(&ThemeValue::Color(Color::from_hex("#fedcba").unwrap()))
        );
    }

    #[test]
    fn nocturno_only_overrides_tokens_that_differ_from_base() {
        let dir = TempDir::new("diff-base");
        let base = load_theme(&dir.0, "base");
        assert!(base.1.is_empty());
        let raw: toml::Table =
            toml::from_str(include_str!("../../../themes/nocturno.toml")).unwrap();
        let (nocturno, errs) = load_theme(&dir.0, "nocturno");
        assert!(errs.is_empty());
        assert_ne!(nocturno, base.0);

        fn check(
            prefix: &str,
            t: &toml::Table,
            base: &HashMap<String, ThemeValue>,
            noct: &HashMap<String, ThemeValue>,
        ) {
            for (k, v) in t {
                if prefix.is_empty() && k == "extends" {
                    continue;
                }
                let path = if prefix.is_empty() {
                    k.clone()
                } else {
                    format!("{prefix}.{k}")
                };
                match v {
                    toml::Value::Table(sub) => check(&path, sub, base, noct),
                    toml::Value::Array(arr) => {
                        for i in 0..arr.len() {
                            let p = format!("{path}.{i}");
                            assert_ne!(noct.get(&p), base.get(&p), "duplicate token {p}");
                        }
                    }
                    _ => assert_ne!(noct.get(&path), base.get(&path), "duplicate token {path}"),
                }
            }
        }
        check("", &raw, &base.0, &nocturno);
    }

    #[test]
    fn watcher_wakes_within_100ms_on_save() {
        let dir = TempDir::new("watch");
        dir.write("config.toml", "theme = \"nocturno\"\n");

        let (tx, rx) = mpsc::channel();
        let watcher = watch(
            &dir.0,
            Waker::new(move || {
                let _ = tx.send(Instant::now());
            }),
        );
        assert!(
            watcher.error().is_none(),
            "watch err: {:?}",
            watcher.error()
        );

        // Give OS backends (e.g. macOS FSEvents) time to finish registering, then retry writes if needed.
        std::thread::sleep(Duration::from_millis(100));
        while rx.try_recv().is_ok() {}

        let mut elapsed = None;
        for attempt in 0..5 {
            let start = Instant::now();
            dir.write("config.toml", &format!("theme = \"papel\"\n# {attempt}\n"));
            if let Ok(woken_at) = rx.recv_timeout(Duration::from_millis(150)) {
                elapsed = Some(woken_at.duration_since(start));
                break;
            }
        }
        let elapsed = elapsed.expect("watcher did not notify in time");
        assert!(
            elapsed <= Duration::from_millis(100),
            "reload notice took {elapsed:?} (> 100ms)"
        );
        let reloaded = load(&dir.0);
        assert_eq!(reloaded.config.theme, ThemeChoice::Fixed("papel".into()));
    }
}
