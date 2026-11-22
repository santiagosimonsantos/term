use std::collections::HashMap;
use std::fs;
use std::io::ErrorKind;
use std::path::Path;

use serde::Deserialize;
use serde::de::DeserializeOwned;
use term_core::{Command, KeyChord};

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(untagged)]
pub enum ThemeChoice {
    Fixed(String),
    Auto { light: String, dark: String },
}

impl Default for ThemeChoice {
    fn default() -> Self {
        Self::Fixed("nocturno".into())
    }
}

impl ThemeChoice {
    pub fn resolve(&self, dark_mode: bool) -> &str {
        match self {
            Self::Fixed(name) => name,
            Self::Auto { light, dark } => {
                if dark_mode {
                    dark
                } else {
                    light
                }
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(default)]
pub struct FontConfig {
    pub family: String,
    pub size: f32,
    pub line_height: f32,
}

impl Default for FontConfig {
    fn default() -> Self {
        Self {
            family: "JetBrains Mono".into(),
            size: 13.5,
            line_height: 1.15,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Decorations {
    Full,
    #[default]
    Minimal,
    None,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(default)]
pub struct WindowConfig {
    pub padding: f32,
    pub opacity: f32,
    pub blur: bool,
    pub decorations: Decorations,
}

impl Default for WindowConfig {
    fn default() -> Self {
        Self {
            padding: 8.0,
            opacity: 0.97,
            blur: true,
            decorations: Decorations::Minimal,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CursorStyle {
    #[default]
    Block,
    Beam,
    Underline,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct CursorConfig {
    pub style: CursorStyle,
    pub blink: bool,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(default)]
pub struct ZoneConfig {
    pub component: String,
    pub width: Option<f32>,
    pub height: Option<f32>,
    pub size: Option<f32>,
    pub visible: bool,
}

impl Default for ZoneConfig {
    fn default() -> Self {
        Self {
            component: String::new(),
            width: None,
            height: None,
            size: None,
            visible: true,
        }
    }
}

impl ZoneConfig {
    pub fn extent(&self) -> Option<f32> {
        self.size.or(self.width).or(self.height)
    }
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(default)]
pub struct LayoutConfig {
    pub left: Option<ZoneConfig>,
    pub right: Option<ZoneConfig>,
    pub top: Option<ZoneConfig>,
    pub bottom: Option<ZoneConfig>,
    pub center: String,
}

impl Default for LayoutConfig {
    fn default() -> Self {
        Self {
            left: None,
            right: None,
            top: None,
            bottom: None,
            center: "tabs(shell)".into(),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Config {
    pub theme: ThemeChoice,
    pub font: FontConfig,
    pub window: WindowConfig,
    pub cursor: CursorConfig,
    pub layout: LayoutConfig,
    pub keys: Vec<(KeyChord, Command)>,
    pub modules: HashMap<String, serde_json::Value>,
}

impl Config {
    pub fn module(&self, name: &str) -> &serde_json::Value {
        static NULL: serde_json::Value = serde_json::Value::Null;
        self.modules.get(name).unwrap_or(&NULL)
    }
}

pub(crate) fn load_config(
    dir: &Path,
    fallback: Option<&Config>,
    errors: &mut Vec<String>,
) -> Config {
    let base = fallback.cloned().unwrap_or_default();
    let path = dir.join("config.toml");
    let text = match fs::read_to_string(&path) {
        Ok(t) => t,
        Err(e) if e.kind() == ErrorKind::NotFound => return base,
        Err(e) => {
            errors.push(format!("{}: {e}", path.display()));
            return base;
        }
    };
    let table: toml::Table = match toml::from_str(&text) {
        Ok(t) => t,
        Err(e) => {
            errors.push(format!("config.toml: {e}"));
            return base;
        }
    };
    parse_sections(&table, &base, errors)
}

fn parse_sections(table: &toml::Table, fallback: &Config, errors: &mut Vec<String>) -> Config {
    Config {
        theme: section(table, "theme", &fallback.theme, errors),
        font: parse_font(table, &fallback.font, errors),
        window: parse_window(table, &fallback.window, errors),
        cursor: section(table, "cursor", &fallback.cursor, errors),
        layout: section(table, "layout", &fallback.layout, errors),
        keys: parse_keys(table, &fallback.keys, errors),
        modules: parse_modules(table, &fallback.modules, errors),
    }
}

fn section<T: DeserializeOwned + Default + Clone>(
    table: &toml::Table,
    key: &str,
    fallback: &T,
    errors: &mut Vec<String>,
) -> T {
    let Some(val) = table.get(key) else {
        return T::default();
    };
    match val.clone().try_into() {
        Ok(v) => v,
        Err(e) => {
            errors.push(format!("config.{key}: {e}"));
            fallback.clone()
        }
    }
}

fn parse_font(table: &toml::Table, fallback: &FontConfig, errors: &mut Vec<String>) -> FontConfig {
    let mut font: FontConfig = section(table, "font", fallback, errors);
    if font.family.trim().is_empty() {
        errors.push("config.font.family: must not be empty".into());
        font.family = fallback.family.clone();
    }
    if !font.size.is_finite() || font.size <= 0.0 {
        errors.push(format!("config.font.size: invalid value {}", font.size));
        font.size = fallback.size;
    }
    if !font.line_height.is_finite() || font.line_height <= 0.0 {
        errors.push(format!(
            "config.font.line_height: invalid value {}",
            font.line_height
        ));
        font.line_height = fallback.line_height;
    }
    font
}

fn parse_window(
    table: &toml::Table,
    fallback: &WindowConfig,
    errors: &mut Vec<String>,
) -> WindowConfig {
    let mut win: WindowConfig = section(table, "window", fallback, errors);
    if !win.padding.is_finite() || win.padding < 0.0 {
        errors.push(format!(
            "config.window.padding: invalid value {}",
            win.padding
        ));
        win.padding = fallback.padding;
    }
    if !win.opacity.is_finite() || !(0.0..=1.0).contains(&win.opacity) {
        errors.push(format!(
            "config.window.opacity: invalid value {}",
            win.opacity
        ));
        win.opacity = fallback.opacity;
    }
    win
}

fn parse_keys(
    table: &toml::Table,
    fallback: &[(KeyChord, Command)],
    errors: &mut Vec<String>,
) -> Vec<(KeyChord, Command)> {
    let Some(val) = table.get("keys") else {
        return Vec::new();
    };
    let Some(map) = val.as_table() else {
        errors.push("config.keys: expected a table".into());
        return fallback.to_vec();
    };
    let mut keys = Vec::with_capacity(map.len());
    for (chord_str, cmd_val) in map {
        let Some(chord) = KeyChord::parse(chord_str) else {
            errors.push(format!("config.keys: invalid key chord '{chord_str}'"));
            continue;
        };
        let cmd = cmd_val.as_str().and_then(Command::parse);
        match cmd {
            Some(cmd) => keys.push((chord, cmd)),
            None => {
                errors.push(format!(
                    "config.keys.{chord_str}: invalid command {:?}",
                    cmd_val
                ));
                if let Some((_, prev_cmd)) = fallback.iter().find(|(c, _)| *c == chord) {
                    keys.push((chord, prev_cmd.clone()));
                }
            }
        }
    }
    keys
}

fn parse_modules(
    table: &toml::Table,
    fallback: &HashMap<String, serde_json::Value>,
    errors: &mut Vec<String>,
) -> HashMap<String, serde_json::Value> {
    let Some(val) = table.get("modules") else {
        return HashMap::new();
    };
    let Some(map) = val.as_table() else {
        errors.push("config.modules: expected a table".into());
        return fallback.clone();
    };
    let mut out = HashMap::with_capacity(map.len());
    for (name, mod_val) in map {
        match serde_json::to_value(mod_val) {
            Ok(json) => {
                out.insert(name.clone(), json);
            }
            Err(e) => errors.push(format!("config.modules.{name}: {e}")),
        }
    }
    out
}
