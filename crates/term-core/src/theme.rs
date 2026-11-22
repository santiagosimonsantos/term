use std::collections::HashMap;

use crate::color::Color;

/// A token a module uses, with the token it falls back to when the theme lacks it
/// (`sidebar.bg` -> `ui.bg`). Fallbacks are token names, never colors, so every
/// visible value lives in a theme file and an incomplete theme never breaks a module.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TokenDecl {
    pub name: &'static str,
    pub fallback: Option<&'static str>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ThemeValue {
    Color(Color),
    /// Sizes, spacings, radii, opacities.
    Number(f32),
}

/// Resolved theme: flat dotted tokens (`ui.sidebar.bg`, `terminal.ansi.3`), already merged
/// along `extends` by `term-config`.
#[derive(Clone, Debug, Default)]
pub struct Theme {
    values: HashMap<String, ThemeValue>,
    fallbacks: HashMap<&'static str, &'static str>,
}

const MAX_FALLBACK_DEPTH: usize = 8;

impl Theme {
    pub fn new(values: HashMap<String, ThemeValue>, decls: &[TokenDecl]) -> Theme {
        let fallbacks = decls
            .iter()
            .filter_map(|d| d.fallback.map(|f| (d.name, f)))
            .collect();
        Theme { values, fallbacks }
    }

    pub fn get(&self, token: &str) -> Option<ThemeValue> {
        let mut t = token;
        for _ in 0..MAX_FALLBACK_DEPTH {
            if let Some(v) = self.values.get(t) {
                return Some(*v);
            }
            t = self.fallbacks.get(t)?;
        }
        None
    }

    /// Transparent when unresolved; `missing` reports those at load time.
    pub fn color(&self, token: &str) -> Color {
        match self.get(token) {
            Some(ThemeValue::Color(c)) => c,
            _ => Color::TRANSPARENT,
        }
    }

    pub fn number(&self, token: &str) -> f32 {
        match self.get(token) {
            Some(ThemeValue::Number(n)) => n,
            _ => 0.0,
        }
    }

    /// Declared tokens that resolve to nothing, for the config error notice.
    pub fn missing<'a>(&self, decls: &'a [TokenDecl]) -> Vec<&'a str> {
        decls
            .iter()
            .filter(|d| self.get(d.name).is_none())
            .map(|d| d.name)
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decls() -> Vec<TokenDecl> {
        vec![
            TokenDecl {
                name: "ui.bg",
                fallback: None,
            },
            TokenDecl {
                name: "sidebar.bg",
                fallback: Some("ui.bg"),
            },
            TokenDecl {
                name: "loop.a",
                fallback: Some("loop.b"),
            },
            TokenDecl {
                name: "loop.b",
                fallback: Some("loop.a"),
            },
        ]
    }

    #[test]
    fn falls_back_to_declared_token() {
        let bg = Color::from_hex("#111114").unwrap();
        let t = Theme::new(
            HashMap::from([("ui.bg".into(), ThemeValue::Color(bg))]),
            &decls(),
        );
        assert_eq!(t.color("sidebar.bg"), bg);
    }

    #[test]
    fn own_value_wins_over_fallback() {
        let t = Theme::new(
            HashMap::from([
                ("ui.bg".into(), ThemeValue::Color(Color::TRANSPARENT)),
                ("sidebar.bg".into(), ThemeValue::Number(1.0)),
            ]),
            &decls(),
        );
        assert_eq!(t.number("sidebar.bg"), 1.0);
    }

    #[test]
    fn cycles_and_gaps_are_missing_not_panics() {
        let d = decls();
        let t = Theme::new(HashMap::new(), &d);
        assert_eq!(t.color("loop.a"), Color::TRANSPARENT);
        assert_eq!(t.missing(&d), ["ui.bg", "sidebar.bg", "loop.a", "loop.b"]);
    }
}
