use term_core::{
    Event, Key, KeyEvent, Mods, MouseButton, MouseEvent, MouseKind, NamedKey, Point, ScrollUnit,
};
use winit::dpi::PhysicalPosition;
use winit::event::{
    ElementState, Ime, KeyEvent as WinitKeyEvent, MouseButton as WinitMouseButton, MouseScrollDelta,
};
use winit::keyboard::{Key as WinitKey, ModifiersState, NamedKey as WinitNamedKey};

pub fn translate_mods(m: ModifiersState) -> Mods {
    let mut out = Mods::NONE;
    if m.shift_key() {
        out = out | Mods::SHIFT;
    }
    if m.control_key() {
        out = out | Mods::CTRL;
    }
    if m.alt_key() {
        out = out | Mods::ALT;
    }
    if m.super_key() {
        out = out | Mods::SUPER;
    }
    out
}

pub fn from_winit_key_event(ev: &WinitKeyEvent, mods: ModifiersState) -> Vec<Event> {
    translate_key(
        &ev.logical_key,
        mods,
        ev.state == ElementState::Pressed,
        ev.repeat,
        ev.text.as_deref(),
    )
}

pub fn translate_key(
    logical_key: &WinitKey,
    mods_state: ModifiersState,
    pressed: bool,
    repeat: bool,
    text: Option<&str>,
) -> Vec<Event> {
    let mods = translate_mods(mods_state);
    let mut out = Vec::with_capacity(2);
    if let Some(key) = map_key(logical_key) {
        out.push(Event::Key(KeyEvent {
            key,
            mods,
            pressed,
            repeat,
        }));
    }
    let suppress_text =
        (mods.contains(Mods::CTRL) && !mods.contains(Mods::ALT)) || mods.contains(Mods::SUPER);
    if pressed
        && !suppress_text
        && let Some(t) = text
        && !t.is_empty()
        && !t.chars().all(char::is_control)
    {
        out.push(Event::Text(t.to_string()));
    }
    out
}

pub fn translate_ime(ime: Ime) -> Option<Event> {
    match ime {
        Ime::Commit(text) if !text.is_empty() => Some(Event::Text(text)),
        _ => None,
    }
}

pub fn translate_mouse_button(btn: WinitMouseButton) -> Option<MouseButton> {
    match btn {
        WinitMouseButton::Left => Some(MouseButton::Left),
        WinitMouseButton::Right => Some(MouseButton::Right),
        WinitMouseButton::Middle => Some(MouseButton::Middle),
        _ => None,
    }
}

pub fn translate_cursor(pos: PhysicalPosition<f64>, scale: f64) -> Point {
    let s = scale.max(0.25);
    Point::new((pos.x / s) as f32, (pos.y / s) as f32)
}

pub fn translate_mouse_input(
    pos: Point,
    state: ElementState,
    btn: WinitMouseButton,
    mods: ModifiersState,
) -> Option<Event> {
    let b = translate_mouse_button(btn)?;
    let kind = match state {
        ElementState::Pressed => MouseKind::Down(b),
        ElementState::Released => MouseKind::Up(b),
    };
    Some(Event::Mouse(MouseEvent {
        pos,
        kind,
        mods: translate_mods(mods),
    }))
}

pub fn translate_wheel(
    pos: Point,
    delta: MouseScrollDelta,
    scale: f64,
    mods: ModifiersState,
) -> Event {
    let s = scale.max(0.25);
    let (dx, dy, unit) = match delta {
        MouseScrollDelta::LineDelta(dx, dy) => (dx, dy, ScrollUnit::Lines),
        MouseScrollDelta::PixelDelta(p) => ((p.x / s) as f32, (p.y / s) as f32, ScrollUnit::Pixels),
    };
    Event::Mouse(MouseEvent {
        pos,
        kind: MouseKind::Wheel { dx, dy, unit },
        mods: translate_mods(mods),
    })
}

fn map_key(key: &WinitKey) -> Option<Key> {
    match key {
        WinitKey::Named(n) => map_named(*n).map(Key::Named),
        WinitKey::Character(s) => {
            let mut cs = s.chars();
            let ch = cs.next()?;
            if cs.next().is_some() {
                return None;
            }
            if ch == ' ' {
                return Some(Key::Named(NamedKey::Space));
            }
            let lower = if ch.is_alphabetic() {
                ch.to_lowercase().next().unwrap_or(ch)
            } else {
                ch
            };
            Some(Key::Char(lower))
        }
        _ => None,
    }
}

fn map_named(n: WinitNamedKey) -> Option<NamedKey> {
    Some(match n {
        WinitNamedKey::Enter => NamedKey::Enter,
        WinitNamedKey::Tab => NamedKey::Tab,
        WinitNamedKey::Backspace => NamedKey::Backspace,
        WinitNamedKey::Escape => NamedKey::Escape,
        WinitNamedKey::Space => NamedKey::Space,
        WinitNamedKey::ArrowUp => NamedKey::Up,
        WinitNamedKey::ArrowDown => NamedKey::Down,
        WinitNamedKey::ArrowLeft => NamedKey::Left,
        WinitNamedKey::ArrowRight => NamedKey::Right,
        WinitNamedKey::Home => NamedKey::Home,
        WinitNamedKey::End => NamedKey::End,
        WinitNamedKey::PageUp => NamedKey::PageUp,
        WinitNamedKey::PageDown => NamedKey::PageDown,
        WinitNamedKey::Insert => NamedKey::Insert,
        WinitNamedKey::Delete => NamedKey::Delete,
        WinitNamedKey::F1 => NamedKey::F(1),
        WinitNamedKey::F2 => NamedKey::F(2),
        WinitNamedKey::F3 => NamedKey::F(3),
        WinitNamedKey::F4 => NamedKey::F(4),
        WinitNamedKey::F5 => NamedKey::F(5),
        WinitNamedKey::F6 => NamedKey::F(6),
        WinitNamedKey::F7 => NamedKey::F(7),
        WinitNamedKey::F8 => NamedKey::F(8),
        WinitNamedKey::F9 => NamedKey::F(9),
        WinitNamedKey::F10 => NamedKey::F(10),
        WinitNamedKey::F11 => NamedKey::F(11),
        WinitNamedKey::F12 => NamedKey::F(12),
        WinitNamedKey::F13 => NamedKey::F(13),
        WinitNamedKey::F14 => NamedKey::F(14),
        WinitNamedKey::F15 => NamedKey::F(15),
        WinitNamedKey::F16 => NamedKey::F(16),
        WinitNamedKey::F17 => NamedKey::F(17),
        WinitNamedKey::F18 => NamedKey::F(18),
        WinitNamedKey::F19 => NamedKey::F(19),
        WinitNamedKey::F20 => NamedKey::F(20),
        WinitNamedKey::F21 => NamedKey::F(21),
        WinitNamedKey::F22 => NamedKey::F(22),
        WinitNamedKey::F23 => NamedKey::F(23),
        WinitNamedKey::F24 => NamedKey::F(24),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use term_core::KeyChord;

    #[test]
    fn translates_uppercase_letter_and_emits_text() {
        let evs = translate_key(
            &WinitKey::Character("A".into()),
            ModifiersState::SHIFT,
            true,
            false,
            Some("A"),
        );
        assert_eq!(
            evs,
            vec![
                Event::Key(KeyEvent {
                    key: Key::Char('a'),
                    mods: Mods::SHIFT,
                    pressed: true,
                    repeat: false,
                }),
                Event::Text("A".into()),
            ]
        );
    }

    #[test]
    fn ctrl_and_super_suppress_text_and_match_chords() {
        let evs = translate_key(
            &WinitKey::Character("B".into()),
            ModifiersState::SUPER | ModifiersState::SHIFT,
            true,
            false,
            Some("B"),
        );
        assert_eq!(evs.len(), 1);
        let Event::Key(ke) = &evs[0] else {
            panic!("expected Key");
        };
        assert!(KeyChord::parse("cmd+shift+b").unwrap().matches(ke));

        let ctrl_c = translate_key(
            &WinitKey::Character("c".into()),
            ModifiersState::CONTROL,
            true,
            true,
            Some("\x03"),
        );
        assert_eq!(
            ctrl_c,
            vec![Event::Key(KeyEvent {
                key: Key::Char('c'),
                mods: Mods::CTRL,
                pressed: true,
                repeat: true,
            })]
        );
    }

    #[test]
    fn ctrl_alt_altgr_emits_printable_text() {
        let evs = translate_key(
            &WinitKey::Character("2".into()),
            ModifiersState::CONTROL | ModifiersState::ALT,
            true,
            false,
            Some("@"),
        );
        assert_eq!(
            evs,
            vec![
                Event::Key(KeyEvent {
                    key: Key::Char('2'),
                    mods: Mods::CTRL | Mods::ALT,
                    pressed: true,
                    repeat: false,
                }),
                Event::Text("@".into()),
            ]
        );
    }

    #[test]
    fn translates_named_keys_and_control_text_is_omitted() {
        let enter = translate_key(
            &WinitKey::Named(WinitNamedKey::Enter),
            ModifiersState::CONTROL,
            true,
            false,
            Some("\r"),
        );
        assert_eq!(
            enter,
            vec![Event::Key(KeyEvent {
                key: Key::Named(NamedKey::Enter),
                mods: Mods::CTRL,
                pressed: true,
                repeat: false,
            })]
        );

        let f12 = translate_key(
            &WinitKey::Named(WinitNamedKey::F12),
            ModifiersState::ALT,
            false,
            false,
            None,
        );
        assert_eq!(
            f12,
            vec![Event::Key(KeyEvent {
                key: Key::Named(NamedKey::F(12)),
                mods: Mods::ALT,
                pressed: false,
                repeat: false,
            })]
        );

        let space = translate_key(
            &WinitKey::Character(" ".into()),
            ModifiersState::empty(),
            true,
            false,
            Some(" "),
        );
        assert_eq!(
            space,
            vec![
                Event::Key(KeyEvent {
                    key: Key::Named(NamedKey::Space),
                    mods: Mods::NONE,
                    pressed: true,
                    repeat: false,
                }),
                Event::Text(" ".into()),
            ]
        );
    }

    #[test]
    fn translates_ime_and_mouse_dpi() {
        assert_eq!(
            translate_ime(Ime::Commit("ñ".into())),
            Some(Event::Text("ñ".into()))
        );
        assert_eq!(translate_ime(Ime::Preedit("a".into(), None)), None);

        let pos = translate_cursor(PhysicalPosition::new(200.0, 100.0), 2.0);
        assert_eq!(pos, Point::new(100.0, 50.0));

        let wheel = translate_wheel(
            pos,
            MouseScrollDelta::PixelDelta(PhysicalPosition::new(24.0, -48.0)),
            2.0,
            ModifiersState::SHIFT,
        );
        assert_eq!(
            wheel,
            Event::Mouse(MouseEvent {
                pos,
                kind: MouseKind::Wheel {
                    dx: 12.0,
                    dy: -24.0,
                    unit: ScrollUnit::Pixels,
                },
                mods: Mods::SHIFT,
            })
        );
    }

    #[test]
    fn translates_full_named_key_table_and_mouse_buttons() {
        let pairs = [
            (WinitNamedKey::Enter, NamedKey::Enter),
            (WinitNamedKey::Tab, NamedKey::Tab),
            (WinitNamedKey::Backspace, NamedKey::Backspace),
            (WinitNamedKey::Escape, NamedKey::Escape),
            (WinitNamedKey::Space, NamedKey::Space),
            (WinitNamedKey::ArrowUp, NamedKey::Up),
            (WinitNamedKey::ArrowDown, NamedKey::Down),
            (WinitNamedKey::ArrowLeft, NamedKey::Left),
            (WinitNamedKey::ArrowRight, NamedKey::Right),
            (WinitNamedKey::Home, NamedKey::Home),
            (WinitNamedKey::End, NamedKey::End),
            (WinitNamedKey::PageUp, NamedKey::PageUp),
            (WinitNamedKey::PageDown, NamedKey::PageDown),
            (WinitNamedKey::Insert, NamedKey::Insert),
            (WinitNamedKey::Delete, NamedKey::Delete),
            (WinitNamedKey::F1, NamedKey::F(1)),
            (WinitNamedKey::F12, NamedKey::F(12)),
            (WinitNamedKey::F24, NamedKey::F(24)),
        ];
        for (wk, expected) in pairs {
            let evs = translate_key(
                &WinitKey::Named(wk),
                ModifiersState::empty(),
                true,
                false,
                None,
            );
            assert_eq!(
                evs,
                vec![Event::Key(KeyEvent {
                    key: Key::Named(expected),
                    mods: Mods::NONE,
                    pressed: true,
                    repeat: false,
                })]
            );
        }

        let pos = Point::new(10.0, 20.0);
        for (wb, eb) in [
            (WinitMouseButton::Left, MouseButton::Left),
            (WinitMouseButton::Right, MouseButton::Right),
            (WinitMouseButton::Middle, MouseButton::Middle),
        ] {
            assert_eq!(
                translate_mouse_input(pos, ElementState::Pressed, wb, ModifiersState::ALT),
                Some(Event::Mouse(MouseEvent {
                    pos,
                    kind: MouseKind::Down(eb),
                    mods: Mods::ALT,
                }))
            );
            assert_eq!(
                translate_mouse_input(pos, ElementState::Released, wb, ModifiersState::empty()),
                Some(Event::Mouse(MouseEvent {
                    pos,
                    kind: MouseKind::Up(eb),
                    mods: Mods::NONE,
                }))
            );
        }
        assert_eq!(
            translate_mouse_input(
                pos,
                ElementState::Pressed,
                WinitMouseButton::Back,
                ModifiersState::empty()
            ),
            None
        );
        assert_eq!(
            translate_wheel(
                pos,
                MouseScrollDelta::LineDelta(0.0, 3.0),
                2.0,
                ModifiersState::empty()
            ),
            Event::Mouse(MouseEvent {
                pos,
                kind: MouseKind::Wheel {
                    dx: 0.0,
                    dy: 3.0,
                    unit: ScrollUnit::Lines,
                },
                mods: Mods::NONE,
            })
        );
    }
}
