use crate::geom::Point;

/// Input that reaches a component: the focused one for keys/text/paste,
/// the one under the pointer for mouse events.
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    Key(KeyEvent),
    /// Committed text, IME included. Arrives after the `Key` it came from, if any.
    Text(String),
    Paste(String),
    Mouse(MouseEvent),
    Focus(bool),
    Bus(BusEvent),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Handled {
    Yes,
    No,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Mods(u8);

impl Mods {
    pub const NONE: Mods = Mods(0);
    pub const SHIFT: Mods = Mods(1);
    pub const CTRL: Mods = Mods(2);
    pub const ALT: Mods = Mods(4);
    /// `cmd` on macOS, `super`/`win` elsewhere.
    pub const SUPER: Mods = Mods(8);

    pub const fn union(self, o: Mods) -> Mods {
        Mods(self.0 | o.0)
    }

    pub const fn contains(self, o: Mods) -> bool {
        self.0 & o.0 == o.0
    }
}

impl std::ops::BitOr for Mods {
    type Output = Mods;
    fn bitor(self, o: Mods) -> Mods {
        self.union(o)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum NamedKey {
    Enter,
    Tab,
    Backspace,
    Escape,
    Space,
    Up,
    Down,
    Left,
    Right,
    Home,
    End,
    PageUp,
    PageDown,
    Insert,
    Delete,
    F(u8),
}

/// Logical key after the keyboard layout; `Char` is lowercase for letters.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Key {
    Char(char),
    Named(NamedKey),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KeyEvent {
    pub key: Key,
    pub mods: Mods,
    pub pressed: bool,
    pub repeat: bool,
}

/// What a binding in `[keys]` matches: `cmd+shift+a`, `ctrl+enter`, `f5`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct KeyChord {
    pub mods: Mods,
    pub key: Key,
}

impl KeyChord {
    pub fn parse(s: &str) -> Option<KeyChord> {
        let mut mods = Mods::NONE;
        let parts: Vec<&str> = s.split('+').map(str::trim).collect();
        let (last, rest) = parts.split_last()?;
        for m in rest {
            mods = mods
                | match m.to_ascii_lowercase().as_str() {
                    "shift" => Mods::SHIFT,
                    "ctrl" | "control" => Mods::CTRL,
                    "alt" | "opt" | "option" => Mods::ALT,
                    "cmd" | "super" | "win" => Mods::SUPER,
                    _ => return None,
                };
        }
        let l = last.to_ascii_lowercase();
        let key = match l.as_str() {
            "enter" | "return" => Key::Named(NamedKey::Enter),
            "tab" => Key::Named(NamedKey::Tab),
            "backspace" => Key::Named(NamedKey::Backspace),
            "esc" | "escape" => Key::Named(NamedKey::Escape),
            "space" => Key::Named(NamedKey::Space),
            "up" => Key::Named(NamedKey::Up),
            "down" => Key::Named(NamedKey::Down),
            "left" => Key::Named(NamedKey::Left),
            "right" => Key::Named(NamedKey::Right),
            "home" => Key::Named(NamedKey::Home),
            "end" => Key::Named(NamedKey::End),
            "pageup" => Key::Named(NamedKey::PageUp),
            "pagedown" => Key::Named(NamedKey::PageDown),
            "insert" => Key::Named(NamedKey::Insert),
            "delete" => Key::Named(NamedKey::Delete),
            f if f.len() > 1 && f.starts_with('f') => match f[1..].parse::<u8>() {
                Ok(n @ 1..=24) => Key::Named(NamedKey::F(n)),
                _ => return None,
            },
            _ => {
                let mut cs = l.chars();
                match (cs.next(), cs.next()) {
                    (Some(c), None) => Key::Char(c),
                    _ => return None,
                }
            }
        };
        Some(KeyChord { mods, key })
    }

    pub fn matches(&self, ev: &KeyEvent) -> bool {
        ev.pressed && ev.mods == self.mods && ev.key == self.key
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MouseButton {
    Left,
    Right,
    Middle,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum MouseKind {
    Down(MouseButton),
    Up(MouseButton),
    Move,
    /// Mouse wheels report lines; touchpads report logical pixels.
    Wheel {
        dx: f32,
        dy: f32,
        unit: ScrollUnit,
    },
    Enter,
    Leave,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScrollUnit {
    Lines,
    Pixels,
}

/// `pos` is relative to the component's area.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MouseEvent {
    pub pos: Point,
    pub kind: MouseKind,
    pub mods: Mods,
}

/// Internal bus event: `pane.opened`, `pane.output`, `agents.state`…
#[derive(Clone, Debug, PartialEq)]
pub struct BusEvent {
    pub name: String,
    pub payload: serde_json::Value,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_chords() {
        let c = KeyChord::parse("cmd+shift+A").unwrap();
        assert_eq!(c.mods, Mods::SUPER | Mods::SHIFT);
        assert_eq!(c.key, Key::Char('a'));
        assert_eq!(
            KeyChord::parse("f12").unwrap().key,
            Key::Named(NamedKey::F(12))
        );
        assert_eq!(
            KeyChord::parse("ctrl+enter").unwrap().key,
            Key::Named(NamedKey::Enter)
        );
    }

    #[test]
    fn rejects_bad_chords() {
        assert!(KeyChord::parse("hyper+a").is_none());
        assert!(KeyChord::parse("ctrl+ab").is_none());
        assert!(KeyChord::parse("f25").is_none());
        assert!(KeyChord::parse("").is_none());
    }

    #[test]
    fn chord_matches_exact_mods_on_press() {
        let c = KeyChord::parse("ctrl+b").unwrap();
        let mut ev = KeyEvent {
            key: Key::Char('b'),
            mods: Mods::CTRL,
            pressed: true,
            repeat: false,
        };
        assert!(c.matches(&ev));
        ev.mods = Mods::CTRL | Mods::SHIFT;
        assert!(!c.matches(&ev));
    }
}
