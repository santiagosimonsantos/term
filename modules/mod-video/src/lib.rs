pub mod cast;
pub mod player;

use serde_json::{Value, json};
use term_core::{Command, Component, Ctx, Module, ModuleRegistry};

use crate::player::Cast;

#[derive(Default)]
pub struct VideoModule {
    enabled: bool,
}

impl VideoModule {
    pub fn is_enabled(&self) -> bool {
        self.enabled
    }
}

impl Module for VideoModule {
    fn name(&self) -> &'static str {
        "video"
    }

    fn register(&mut self, reg: &mut ModuleRegistry<'_>) {
        reg.component("cast");
        reg.command("cast.open", "Open an asciinema .cast recording in a tab");
        reg.subscribe("app.sync");
        reg.subscribe("font.changed");
        reg.token("terminal.foreground", None);
        reg.token("terminal.background", None);
        reg.token("terminal.cursor", None);
        reg.token("terminal.ansi.0", None);
        reg.token("terminal.ansi.1", None);
        reg.token("terminal.ansi.2", None);
        reg.token("terminal.ansi.3", None);
        reg.token("terminal.ansi.4", None);
        reg.token("terminal.ansi.5", None);
        reg.token("terminal.ansi.6", None);
        reg.token("terminal.ansi.7", None);
        reg.token("terminal.bright.0", None);
        reg.token("terminal.bright.1", None);
        reg.token("terminal.bright.2", None);
        reg.token("terminal.bright.3", None);
        reg.token("terminal.bright.4", None);
        reg.token("terminal.bright.5", None);
        reg.token("terminal.bright.6", None);
        reg.token("terminal.bright.7", None);
        reg.token("ui.fg", None);
        reg.token("ui.muted", None);
        reg.token("ui.surface", None);
        reg.token("ui.border.idle", None);
        reg.token("widget.badge.bg", Some("ui.surface"));
        reg.token("widget.badge.fg", Some("ui.fg"));
        reg.token("widget.badge.border", Some("ui.border.idle"));
    }

    fn start(&mut self, config: &Value, _cx: &mut Ctx) {
        self.enabled = config
            .get("enabled")
            .and_then(Value::as_bool)
            .unwrap_or(false);
    }

    fn create(&mut self, kind: &str, config: &Value, cx: &mut Ctx) -> Option<Box<dyn Component>> {
        if kind != "cast" {
            return None;
        }
        let enabled = config
            .get("enabled")
            .and_then(Value::as_bool)
            .unwrap_or(self.enabled);
        if !enabled {
            return None;
        }
        let (cast, title) = Cast::from_config(config, cx.waker());
        if let Some(slot) = cx.slot {
            cx.publish("pane.title", json!({ "slot": slot.0, "title": title }));
        }
        Some(Box::new(cast))
    }

    fn command(&mut self, cmd: &Command, cx: &mut Ctx) -> Result<(), String> {
        match cmd.name.as_str() {
            "cast.open" => {
                if !self.enabled {
                    return Err(
                        "video module is disabled (set [modules.video] enabled = true)".into(),
                    );
                }
                if cmd.args.len() != 1 || cmd.args[0].is_empty() {
                    return Err("usage: cast.open <file>".into());
                }
                let payload = json!({ "file": cmd.args[0] }).to_string();
                cx.run(Command::new("tab.new", vec!["cast".into(), payload]));
                Ok(())
            }
            _ => Err(format!("unknown video command: {}", cmd.name)),
        }
    }
}
