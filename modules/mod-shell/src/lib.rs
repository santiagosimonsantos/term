use std::ffi::OsString;
use std::io::Read;
use std::sync::{Arc, Mutex, Weak};
use std::thread::{self, JoinHandle};

use term_core::{
    CellAttrs, Command, Component, Ctx, Effect, Event, Handled, Key, KeyEvent, Mods, Module,
    ModuleRegistry, MouseButton, MouseKind, NamedKey, Point, Prim, Rect, Scene, Size, Theme,
};
use term_core::{CellGrid, Color};
use term_pty::{Pty, SpawnOptions};
use term_vt::{CursorShape, Palette, Vt};

#[derive(Default)]
pub struct ShellModule {
    active: Arc<Mutex<Option<Weak<Mutex<ViewState>>>>>,
}

#[derive(Default)]
struct ViewState {
    selection: Option<String>,
    scroll: Option<ScrollAction>,
}

#[derive(Clone, Copy)]
enum ScrollAction {
    Delta(i32),
    Top,
    Bottom,
}

struct ShellPalette {
    vt: Palette,
    selection: Color,
}

#[derive(Default)]
struct Modes {
    state: u8,
    params: Vec<u8>,
    application_cursor: bool,
    bracketed_paste: bool,
}

impl Modes {
    fn feed(&mut self, bytes: &[u8]) {
        for &byte in bytes {
            match self.state {
                0 if byte == 0x1b => self.state = 1,
                1 if byte == b'[' => {
                    self.params.clear();
                    self.state = 2;
                }
                1 => self.state = u8::from(byte == 0x1b),
                2 if (0x40..=0x7e).contains(&byte) => {
                    self.finish_csi(byte);
                    self.state = 0;
                }
                2 if self.params.len() < 128 => self.params.push(byte),
                2 => self.state = 0,
                _ => self.state = 0,
            }
        }
    }

    fn finish_csi(&mut self, final_byte: u8) {
        if !matches!(final_byte, b'h' | b'l') || self.params.first() != Some(&b'?') {
            return;
        }
        let enabled = final_byte == b'h';
        for value in self.params[1..].split(|byte| *byte == b';') {
            match value {
                b"1" => self.application_cursor = enabled,
                b"2004" => self.bracketed_paste = enabled,
                _ => {}
            }
        }
    }
}

struct Shell {
    pty: Option<Pty>,
    reader: Option<JoinHandle<()>>,
    vt: Arc<Mutex<Vt>>,
    modes: Arc<Mutex<Modes>>,
    view: Arc<Mutex<ViewState>>,
    active: Arc<Mutex<Option<Weak<Mutex<ViewState>>>>>,
    selection_start: Option<(usize, usize)>,
    selection_end: Option<(usize, usize)>,
    pending_alt: bool,
    origin: Point,
    cell: Size,
    damaged: bool,
}

impl Module for ShellModule {
    fn name(&self) -> &'static str {
        "shell"
    }

    fn register(&mut self, reg: &mut ModuleRegistry<'_>) {
        reg.component("shell");
        reg.command("shell.new", "Create a shell component");
        reg.command("shell.copy", "Copy the shell selection");
        reg.command("shell.paste", "Paste clipboard text into the shell");
        reg.command("shell.scroll", "Scroll the shell viewport");
        reg.token("terminal.foreground", None);
        reg.token("terminal.background", None);
        reg.token("terminal.cursor", None);
        reg.token("terminal.selection", None);
        reg.token("terminal.ansi", None);
        reg.token("terminal.bright", None);
        reg.token("shell.selection", Some("terminal.selection"));
        reg.key("ctrl+shift+c", "shell.copy");
        reg.key("ctrl+shift+v", "shell.paste");
    }

    fn create(
        &mut self,
        kind: &str,
        config: &serde_json::Value,
        cx: &mut Ctx,
    ) -> Option<Box<dyn Component>> {
        if kind != "shell" {
            return None;
        }
        make_shell(config, self.active.clone(), cx.waker())
            .map(|shell| Box::new(shell) as Box<dyn Component>)
    }

    fn command(&mut self, cmd: &Command, cx: &mut Ctx) -> Result<(), String> {
        match cmd.name.as_str() {
            "shell.new" => {
                cx.publish("shell.new", serde_json::Value::Null);
                Ok(())
            }
            "shell.copy" => {
                let state = self.active_view()?;
                if let Some(text) = state
                    .lock()
                    .map_err(|_| "shell state poisoned")?
                    .selection
                    .clone()
                {
                    cx.effect(Effect::CopyToClipboard(text));
                }
                Ok(())
            }
            "shell.paste" => {
                cx.effect(Effect::RequestPaste);
                Ok(())
            }
            "shell.scroll" => {
                let action = parse_scroll(cmd.args.first().map(String::as_str).unwrap_or("3"))?;
                let state = self.active_view()?;
                state.lock().map_err(|_| "shell state poisoned")?.scroll = Some(action);
                cx.waker().wake();
                Ok(())
            }
            _ => Err(format!("unknown shell command: {}", cmd.name)),
        }
    }
}

impl ShellModule {
    fn active_view(&self) -> Result<Arc<Mutex<ViewState>>, String> {
        self.active
            .lock()
            .map_err(|_| "shell state poisoned")?
            .as_ref()
            .and_then(Weak::upgrade)
            .ok_or_else(|| "no active shell".into())
    }
}

impl Component for Shell {
    fn on_event(&mut self, ev: &Event, cx: &mut Ctx) -> Handled {
        if cx.focused
            && let Ok(mut active) = self.active.lock()
        {
            *active = Some(Arc::downgrade(&self.view));
        }
        match ev {
            Event::Key(key) => self.key(*key),
            Event::Text(text) => self.write_text(text, false),
            Event::Paste(text) => self.write_text(text, true),
            Event::Mouse(mouse) => self.mouse(*mouse, cx),
            Event::Focus(false) => {
                if let Ok(mut active) = self.active.lock()
                    && active
                        .as_ref()
                        .and_then(Weak::upgrade)
                        .is_some_and(|view| Arc::ptr_eq(&view, &self.view))
                {
                    *active = None;
                }
                Handled::Yes
            }
            Event::Focus(true) => Handled::Yes,
            Event::Bus(_) => Handled::No,
        }
    }

    fn draw(&mut self, area: Rect, scene: &mut Scene, theme: &Theme) {
        if let Ok(mut view) = self.view.lock()
            && let Some(scroll) = view.scroll.take()
        {
            if let Ok(mut vt) = self.vt.lock() {
                apply_scroll(&mut vt, scroll);
            }
            self.damaged = true;
        }
        let Ok(vt) = self.vt.lock() else {
            return;
        };
        let palette = palette(theme);
        let mut grid = vt.grid(&palette.vt);
        let cols = f32::from(grid.cols.max(1));
        let rows = f32::from(grid.rows.max(1));
        self.origin = Point::new(area.x, area.y);
        self.cell = Size::new(area.w / cols, area.h / rows);
        grid.origin = self.origin;
        grid.cell = self.cell;
        self.apply_selection(&mut grid, palette.selection);
        if let Some((col, row, shape)) = vt.cursor()
            && let Some(cell) = grid
                .cells
                .get_mut(usize::from(row) * usize::from(grid.cols) + usize::from(col))
        {
            cell.bg = palette.vt.cursor;
            if shape == CursorShape::Underline {
                cell.attrs = cell.attrs.union(CellAttrs::UNDERLINE);
            }
        }
        scene.push(Prim::Grid(grid));
        drop(vt);
        if let Ok(mut vt) = self.vt.lock() {
            vt.clear_damage();
        }
        self.damaged = false;
    }

    fn damaged(&self) -> bool {
        self.damaged
            || self.vt.lock().is_ok_and(|vt| vt.damaged())
            || self.view.lock().is_ok_and(|view| view.scroll.is_some())
    }
}

impl Drop for Shell {
    fn drop(&mut self) {
        self.pty.take();
        if let Some(reader) = self.reader.take() {
            let _ = reader.join();
        }
    }
}

impl Shell {
    fn key(&mut self, key: KeyEvent) -> Handled {
        if !key.pressed {
            return Handled::Yes;
        }
        let app_cursor = self
            .modes
            .lock()
            .is_ok_and(|modes| modes.application_cursor);
        let bytes = match key.key {
            Key::Char(ch) if key.mods.contains(Mods::CTRL) => control_byte(ch),
            Key::Char(_) => {
                self.pending_alt = key.mods.contains(Mods::ALT);
                return Handled::Yes;
            }
            Key::Named(NamedKey::Space) => return Handled::Yes,
            Key::Named(named) => named_key_bytes(named, app_cursor),
        };
        let Some(mut bytes) = bytes else {
            return Handled::No;
        };
        if key.mods.contains(Mods::ALT) {
            bytes.insert(0, 0x1b);
        }
        self.write(&bytes);
        Handled::Yes
    }

    fn write_text(&mut self, text: &str, paste: bool) -> Handled {
        let bracketed = self.modes.lock().is_ok_and(|modes| modes.bracketed_paste);
        let alt = std::mem::take(&mut self.pending_alt);
        let mut bytes = Vec::with_capacity(text.len() + 13);
        if paste && bracketed {
            bytes.extend_from_slice(b"\x1b[200~");
        }
        if alt && !paste {
            bytes.push(0x1b);
        }
        bytes.extend_from_slice(text.as_bytes());
        if paste && bracketed {
            bytes.extend_from_slice(b"\x1b[201~");
        }
        self.write(&bytes);
        Handled::Yes
    }

    fn write(&mut self, bytes: &[u8]) {
        if let Some(pty) = &self.pty {
            let _ = pty.write(bytes);
        }
        self.damaged = true;
    }

    fn mouse(&mut self, mouse: term_core::MouseEvent, cx: &mut Ctx) -> Handled {
        match mouse.kind {
            MouseKind::Wheel { dy, .. } => {
                if let Ok(mut vt) = self.vt.lock() {
                    let amount = if dy.abs() >= 1.0 {
                        dy.round() as i32
                    } else {
                        (dy / self.cell.h).round() as i32
                    };
                    vt.scroll(-amount);
                }
                self.damaged = true;
                Handled::Yes
            }
            MouseKind::Down(MouseButton::Left) => {
                let position = self.cell_position(mouse.pos);
                self.selection_start = Some(position);
                self.selection_end = Some(position);
                self.damaged = true;
                Handled::Yes
            }
            MouseKind::Move if self.selection_start.is_some() => {
                self.selection_end = Some(self.cell_position(mouse.pos));
                self.damaged = true;
                Handled::Yes
            }
            MouseKind::Up(MouseButton::Left) if self.selection_start.is_some() => {
                self.selection_end = Some(self.cell_position(mouse.pos));
                let selection = self.selected_text();
                if let Ok(mut view) = self.view.lock() {
                    view.selection = selection.clone();
                }
                if let Some(text) = selection {
                    cx.effect(Effect::CopyToClipboard(text));
                }
                self.damaged = true;
                Handled::Yes
            }
            _ => Handled::No,
        }
    }

    fn cell_position(&self, pos: Point) -> (usize, usize) {
        let col = ((pos.x - self.origin.x) / self.cell.w.max(1.0))
            .floor()
            .max(0.0) as usize;
        let row = ((pos.y - self.origin.y) / self.cell.h.max(1.0))
            .floor()
            .max(0.0) as usize;
        (col, row)
    }

    fn selected_text(&self) -> Option<String> {
        let start = self.selection_start?;
        let end = self.selection_end?;
        let Ok(vt) = self.vt.lock() else {
            return None;
        };
        let palette = Palette {
            fg: Color::TRANSPARENT,
            bg: Color::TRANSPARENT,
            cursor: Color::TRANSPARENT,
            ansi: [Color::TRANSPARENT; 16],
        };
        let grid = vt.grid(&palette);
        let first = start
            .1
            .min(end.1)
            .min(usize::from(grid.rows.saturating_sub(1)));
        let last = start
            .1
            .max(end.1)
            .min(usize::from(grid.rows.saturating_sub(1)));
        let left = start
            .0
            .min(end.0)
            .min(usize::from(grid.cols.saturating_sub(1)));
        let right = start
            .0
            .max(end.0)
            .min(usize::from(grid.cols.saturating_sub(1)));
        let mut lines = Vec::new();
        for row in first..=last {
            let mut line = String::new();
            for col in left..=right {
                let cell = &grid.cells[row * usize::from(grid.cols) + col];
                if !cell.attrs.contains(CellAttrs::WIDE_SPACER) {
                    line.push(cell.ch);
                    line.push_str(&cell.extra);
                }
            }
            lines.push(line.trim_end().to_owned());
        }
        Some(lines.join("\n"))
    }

    fn apply_selection(&self, grid: &mut CellGrid, selection_color: Color) {
        let (Some(start), Some(end)) = (self.selection_start, self.selection_end) else {
            return;
        };
        let Ok(view) = self.view.lock() else {
            return;
        };
        let left = start
            .0
            .min(end.0)
            .min(usize::from(grid.cols.saturating_sub(1)));
        let right = start
            .0
            .max(end.0)
            .min(usize::from(grid.cols.saturating_sub(1)));
        let top = start
            .1
            .min(end.1)
            .min(usize::from(grid.rows.saturating_sub(1)));
        let bottom = start
            .1
            .max(end.1)
            .min(usize::from(grid.rows.saturating_sub(1)));
        if view.selection.is_some() {
            for row in top..=bottom {
                for col in left..=right {
                    if let Some(cell) = grid.cells.get_mut(row * usize::from(grid.cols) + col) {
                        cell.bg = selection_color;
                    }
                }
            }
        }
    }
}

fn spawn_options(config: &serde_json::Value) -> SpawnOptions {
    let mut options = SpawnOptions::default();
    if let Some(program) = config.get("program").and_then(serde_json::Value::as_str) {
        options.program = Some(OsString::from(program));
    }
    if let Some(args) = config.get("args").and_then(serde_json::Value::as_array) {
        options.args = args
            .iter()
            .filter_map(serde_json::Value::as_str)
            .map(OsString::from)
            .collect();
    }
    options
}

fn make_shell(
    config: &serde_json::Value,
    active: Arc<Mutex<Option<Weak<Mutex<ViewState>>>>>,
    waker: term_core::Waker,
) -> Option<Shell> {
    let pty = Pty::spawn(&spawn_options(config)).ok()?;
    let reader = pty.reader().ok()?;
    let vt = Arc::new(Mutex::new(Vt::new(80, 24, 10_000)));
    let modes = Arc::new(Mutex::new(Modes::default()));
    let reader_vt = vt.clone();
    let reader_modes = modes.clone();
    let thread = thread::spawn(move || {
        let mut reader = reader;
        let mut bytes = [0u8; 4096];
        loop {
            match reader.read(&mut bytes) {
                Ok(0) => break,
                Ok(len) => {
                    if let Ok(mut terminal) = reader_vt.lock() {
                        terminal.feed(&bytes[..len]);
                    }
                    if let Ok(mut state) = reader_modes.lock() {
                        state.feed(&bytes[..len]);
                    }
                    waker.wake();
                }
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(_) => break,
            }
        }
    });
    Some(Shell {
        pty: Some(pty),
        reader: Some(thread),
        vt,
        modes,
        view: Arc::new(Mutex::new(ViewState::default())),
        active,
        selection_start: None,
        selection_end: None,
        pending_alt: false,
        origin: Point::default(),
        cell: Size::new(1.0, 1.0),
        damaged: true,
    })
}

fn parse_scroll(value: &str) -> Result<ScrollAction, String> {
    match value {
        "top" => Ok(ScrollAction::Top),
        "bottom" => Ok(ScrollAction::Bottom),
        n => n
            .parse::<i32>()
            .map(ScrollAction::Delta)
            .map_err(|_| format!("invalid scroll amount: {n}")),
    }
}

fn apply_scroll(vt: &mut Vt, action: ScrollAction) {
    match action {
        ScrollAction::Delta(lines) => vt.scroll(lines),
        ScrollAction::Top => vt.scroll(i32::MAX / 2),
        ScrollAction::Bottom => vt.scroll(i32::MIN / 2),
    }
}

fn control_byte(ch: char) -> Option<Vec<u8>> {
    let byte = match ch.to_ascii_lowercase() {
        '@' | ' ' => 0,
        'a'..='z' => ch.to_ascii_lowercase() as u8 - b'a' + 1,
        '[' => 0x1b,
        '\\' => 0x1c,
        ']' => 0x1d,
        '^' => 0x1e,
        '_' => 0x1f,
        '?' => 0x7f,
        _ => return None,
    };
    Some(vec![byte])
}

fn named_key_bytes(key: NamedKey, app_cursor: bool) -> Option<Vec<u8>> {
    let bytes: &[u8] = match key {
        NamedKey::Enter => b"\r",
        NamedKey::Tab => b"\t",
        NamedKey::Backspace => b"\x7f",
        NamedKey::Escape => b"\x1b",
        NamedKey::Space => b" ",
        NamedKey::Up => {
            if app_cursor {
                b"\x1bOA"
            } else {
                b"\x1b[A"
            }
        }
        NamedKey::Down => {
            if app_cursor {
                b"\x1bOB"
            } else {
                b"\x1b[B"
            }
        }
        NamedKey::Right => {
            if app_cursor {
                b"\x1bOC"
            } else {
                b"\x1b[C"
            }
        }
        NamedKey::Left => {
            if app_cursor {
                b"\x1bOD"
            } else {
                b"\x1b[D"
            }
        }
        NamedKey::Home => b"\x1b[H",
        NamedKey::End => b"\x1b[F",
        NamedKey::PageUp => b"\x1b[5~",
        NamedKey::PageDown => b"\x1b[6~",
        NamedKey::Insert => b"\x1b[2~",
        NamedKey::Delete => b"\x1b[3~",
        NamedKey::F(n @ 1..=4) => [b"\x1bOP", b"\x1bOQ", b"\x1bOR", b"\x1bOS"][(n - 1) as usize],
        NamedKey::F(n) => match n {
            5 => b"\x1b[15~",
            6 => b"\x1b[17~",
            7 => b"\x1b[18~",
            8 => b"\x1b[19~",
            9 => b"\x1b[20~",
            10 => b"\x1b[21~",
            11 => b"\x1b[23~",
            12 => b"\x1b[24~",
            _ => return None,
        },
    };
    Some(bytes.to_vec())
}

fn palette(theme: &Theme) -> ShellPalette {
    let ansi = std::array::from_fn(|i| {
        let (name, index) = if i < 8 {
            ("terminal.ansi", i)
        } else {
            ("terminal.bright", i - 8)
        };
        theme.color(&format!("{name}.{index}"))
    });
    ShellPalette {
        vt: Palette {
            fg: theme.color("terminal.foreground"),
            bg: theme.color("terminal.background"),
            cursor: theme.color("terminal.cursor"),
            ansi,
        },
        selection: theme.color("shell.selection"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};
    use term_core::{MouseEvent, Waker};

    fn options(script: &str) -> serde_json::Value {
        serde_json::json!({
            "program": "sh",
            "args": ["-c", script]
        })
    }

    fn shell(script: &str) -> Shell {
        make_shell(
            &options(script),
            Arc::new(Mutex::new(None)),
            Waker::new(|| {}),
        )
        .unwrap()
    }

    fn area() -> Rect {
        Rect::new(10.0, 20.0, 80.0, 24.0)
    }

    fn text(scene: &Scene) -> String {
        let Some(Prim::Grid(grid)) = scene.prims.first() else {
            return String::new();
        };
        grid.cells
            .chunks(usize::from(grid.cols))
            .map(|row| row.iter().map(|cell| cell.ch).collect::<String>())
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn scene(shell: &mut Shell, theme: &Theme) -> Scene {
        let mut scene = Scene::default();
        shell.draw(area(), &mut scene, theme);
        scene
    }

    fn wait_scene(shell: &mut Shell, theme: &Theme, needle: &str) -> Scene {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let scene = scene(shell, theme);
            if text(&scene).contains(needle) {
                return scene;
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting for {needle:?}: {}",
                text(&scene)
            );
            thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn text_input_reaches_the_scene_with_a_cursor() {
        let theme = Theme::default();
        let mut shell = shell("stty -echo; printf READY; cat");
        wait_scene(&mut shell, &theme, "READY");
        let mut cx = Ctx::new(None, true, Waker::new(|| {}));
        shell.on_event(&Event::Text("hello\n".into()), &mut cx);
        let scene = wait_scene(&mut shell, &theme, "hello");
        let Prim::Grid(grid) = &scene.prims[0] else {
            panic!("expected grid scene");
        };
        assert_eq!(grid.origin, Point::new(10.0, 20.0));
        assert_eq!(grid.cell, Size::new(1.0, 1.0));
        assert_eq!(grid.cells[90].bg, theme.color("terminal.cursor"));
    }

    #[test]
    fn mouse_selection_copies_selected_cells() {
        let theme = Theme::default();
        let mut shell = shell("printf abc; sleep 1");
        wait_scene(&mut shell, &theme, "abc");
        let mut cx = Ctx::new(None, true, Waker::new(|| {}));
        for (pos, kind) in [
            (Point::new(10.1, 20.1), MouseKind::Down(MouseButton::Left)),
            (Point::new(12.1, 20.1), MouseKind::Move),
            (Point::new(12.1, 20.1), MouseKind::Up(MouseButton::Left)),
        ] {
            shell.on_event(
                &Event::Mouse(MouseEvent {
                    pos,
                    kind,
                    mods: Mods::NONE,
                }),
                &mut cx,
            );
        }
        assert_eq!(cx.take_effects(), [Effect::CopyToClipboard("abc".into())]);
    }

    #[test]
    fn wheel_scrolls_the_terminal_view() {
        let theme = Theme::default();
        let mut shell = shell(
            "i=1; while [ $i -le 30 ]; do printf 'line%02d\\r\\n' $i; i=$((i+1)); done; sleep 1",
        );
        wait_scene(&mut shell, &theme, "line30");
        let before = scene(&mut shell, &theme);
        assert!(text(&before).contains("line09"));
        let mut cx = Ctx::new(None, false, Waker::new(|| {}));
        shell.on_event(
            &Event::Mouse(MouseEvent {
                pos: Point::new(0.0, 0.0),
                kind: MouseKind::Wheel { dx: 0.0, dy: -1.0 },
                mods: Mods::NONE,
            }),
            &mut cx,
        );
        let after = scene(&mut shell, &theme);
        assert!(text(&after).contains("line08"));
    }

    #[test]
    fn paste_uses_bracketed_paste_when_mode_is_enabled() {
        let theme = Theme::default();
        let mut shell = shell("stty raw -echo; printf '\\033[?2004hREADY'; cat -v");
        wait_scene(&mut shell, &theme, "READY");
        assert!(shell.modes.lock().unwrap().bracketed_paste);
        let mut cx = Ctx::new(None, true, Waker::new(|| {}));
        shell.on_event(&Event::Paste("paste".into()), &mut cx);
        wait_scene(&mut shell, &theme, "^[[200~paste^[[201~");
    }

    #[test]
    fn alt_text_is_prefixed_with_escape() {
        let theme = Theme::default();
        let mut shell = shell("stty raw -echo; printf READY; cat -v");
        wait_scene(&mut shell, &theme, "READY");
        let mut cx = Ctx::new(None, true, Waker::new(|| {}));
        shell.on_event(
            &Event::Key(KeyEvent {
                key: Key::Char('x'),
                mods: Mods::ALT,
                pressed: true,
                repeat: false,
            }),
            &mut cx,
        );
        shell.on_event(&Event::Text("x".into()), &mut cx);
        wait_scene(&mut shell, &theme, "^[x");
    }

    #[test]
    fn application_cursor_mode_selects_application_sequences() {
        let mut modes = Modes::default();
        modes.feed(b"\x1b[?1h");
        assert!(modes.application_cursor);
        assert_eq!(
            named_key_bytes(NamedKey::Up, modes.application_cursor),
            Some(b"\x1bOA".to_vec())
        );
        modes.feed(b"\x1b[?1l");
        assert_eq!(
            named_key_bytes(NamedKey::Up, modes.application_cursor),
            Some(b"\x1b[A".to_vec())
        );
    }
}
