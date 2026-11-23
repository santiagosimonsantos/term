use std::collections::{HashMap, VecDeque};
use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::io::{Read, Write};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, Weak};
use std::thread::{self, JoinHandle};

use term_core::{
    CellAttrs, Command, Component, Ctx, Effect, Event, Handled, Key, KeyEvent, Mods, Module,
    ModuleRegistry, MouseButton, MouseKind, NamedKey, Point, Prim, Rect, Scene, ScrollUnit, Size,
    Theme,
};
use term_core::{CellGrid, Color};
use term_pty::{Pty, SpawnOptions};
use term_vt::{CursorShape, Palette, Vt};

const DEFAULT_PASTE_TO_FILE: usize = 4096;

type ShellTargets = Arc<Mutex<HashMap<u64, ShellTarget>>>;

struct ShellTarget {
    writer: Weak<Mutex<File>>,
    vt: Weak<Mutex<Vt>>,
    paste_to_file: usize,
    private_dir: Option<PathBuf>,
    temp_files: Arc<Mutex<Vec<PathBuf>>>,
}

#[derive(Default)]
pub struct ShellModule {
    active: Arc<Mutex<Option<Weak<Mutex<ViewState>>>>>,
    targets: ShellTargets,
    private_dir: Option<PathBuf>,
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

struct Shell {
    slot: u64,
    targets: ShellTargets,
    pty: Option<Pty>,
    writer: Option<Arc<Mutex<File>>>,
    reader: Option<JoinHandle<()>>,
    spawn: Option<SpawnOptions>,
    pending_input: Vec<u8>,
    signals: Arc<Mutex<VecDeque<ShellSignal>>>,
    vt: Arc<Mutex<Vt>>,
    waker: term_core::Waker,
    view: Arc<Mutex<ViewState>>,
    active: Arc<Mutex<Option<Weak<Mutex<ViewState>>>>>,
    paste_to_file: usize,
    private_dir: Option<PathBuf>,
    temp_files: Arc<Mutex<Vec<PathBuf>>>,
    selection_start: Option<(usize, usize)>,
    selection_end: Option<(usize, usize)>,
    ignore_next_text: bool,
    scroll_remainder: f32,
    cell_size: Size,
    last_area: Option<Rect>,
    cols: u16,
    rows: u16,
    damaged: bool,
}

enum ShellSignal {
    Title(String),
    Exited,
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
        reg.command(
            "shell.send",
            "Join arguments with spaces and paste to a slot; without bracketed paste text is unfiltered; --submit adds CR; paste files are removed when the shell closes",
        );
        reg.command("shell.scroll", "Scroll the shell viewport");
        reg.subscribe("app.sync");
        reg.subscribe("font.changed");
        reg.token("terminal.foreground", None);
        reg.token("terminal.background", None);
        reg.token("terminal.cursor", None);
        reg.token("terminal.selection", None);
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
        if config
            .get("cwd")
            .and_then(serde_json::Value::as_str)
            .is_some_and(|cwd| !PathBuf::from(cwd).is_dir())
        {
            return None;
        }
        let slot = cx.slot.map(|slot| slot.0)?;
        if let Some(title) = config.get("title").and_then(serde_json::Value::as_str) {
            cx.publish(
                "pane.title",
                serde_json::json!({ "slot": slot, "title": title }),
            );
        }
        Some(Box::new(make_shell(
            config,
            slot,
            self.active.clone(),
            self.targets.clone(),
            self.private_dir.clone(),
            cx.waker(),
        )))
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
            "shell.send" => {
                let submit = cmd.args.first().is_some_and(|arg| arg == "--submit");
                let slot_index = usize::from(submit);
                let slot = cmd
                    .args
                    .get(slot_index)
                    .ok_or("usage: shell.send [--submit] <slot> <text>")?
                    .parse::<u64>()
                    .map_err(|_| "invalid shell slot")?;
                if cmd.args.len() < slot_index + 2 {
                    return Err("usage: shell.send [--submit] <slot> <text>".into());
                }
                let text = cmd.args[slot_index + 1..].join(" ");
                let target = self
                    .targets
                    .lock()
                    .map_err(|_| "shell targets poisoned")?
                    .get(&slot)
                    .map(|target| ShellTarget {
                        writer: target.writer.clone(),
                        vt: target.vt.clone(),
                        paste_to_file: target.paste_to_file,
                        private_dir: target.private_dir.clone(),
                        temp_files: target.temp_files.clone(),
                    })
                    .ok_or_else(|| format!("no shell at slot {slot}"))?;
                send_to_target(&target, &text, submit)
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
            Event::Text(text) => {
                if std::mem::take(&mut self.ignore_next_text) {
                    Handled::Yes
                } else {
                    self.write_text(text)
                }
            }
            Event::Paste(text) => {
                self.ignore_next_text = false;
                self.write_paste(text, cx)
            }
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
            Event::Bus(event) if event.name == "app.sync" => {
                let slot = cx.slot.map(|slot| slot.0);
                let signals = self
                    .signals
                    .lock()
                    .map(|mut signals| std::mem::take(&mut *signals))
                    .unwrap_or_default();
                for signal in signals {
                    if let Some(slot) = slot {
                        match signal {
                            ShellSignal::Title(title) => cx.publish(
                                "pane.title",
                                serde_json::json!({ "slot": slot, "title": title }),
                            ),
                            ShellSignal::Exited => {
                                cx.publish("pane.exited", serde_json::json!({ "slot": slot }))
                            }
                        }
                    }
                }
                Handled::Yes
            }
            Event::Bus(event) if event.name == "font.changed" => {
                if let Some(cell) = parsed_cell_size(&event.payload)
                    && cell != self.cell_size
                {
                    self.cell_size = cell;
                    self.damaged = true;
                    if let Some(area) = self.last_area {
                        self.resize_to_area(area);
                    }
                }
                Handled::Yes
            }
            Event::Bus(_) => Handled::No,
        }
    }

    fn draw(&mut self, area: Rect, scene: &mut Scene, theme: &Theme) {
        let scroll = self
            .view
            .lock()
            .ok()
            .and_then(|mut view| view.scroll.take());
        if let Some(scroll) = scroll {
            self.clear_selection();
            if let Ok(mut vt) = self.vt.lock() {
                apply_scroll(&mut vt, scroll);
            }
            self.damaged = true;
        }
        self.last_area = Some(area);
        self.resize_to_area(area);
        if self.pty.is_none() && self.spawn.is_some() {
            let result = self.launch(
                self.cols,
                self.rows,
                pixel_dimension(area.w),
                pixel_dimension(area.h),
            );
            if let Err(error) = result
                && let Ok(mut vt) = self.vt.lock()
            {
                vt.feed(format!("PTY: {error}\r\n").as_bytes());
            }
        }
        let Ok(mut vt) = self.vt.lock() else {
            return;
        };
        let palette = palette(theme);
        let mut grid = vt.grid(&palette.vt);
        grid.origin = Point::new(area.x, area.y);
        grid.cell = self.cell_size;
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
        vt.clear_damage();
        self.damaged = false;
    }

    fn damaged(&self) -> bool {
        self.damaged
            || self.signals.lock().is_ok_and(|signals| !signals.is_empty())
            || self.vt.lock().is_ok_and(|vt| vt.damaged())
            || self.view.lock().is_ok_and(|view| view.scroll.is_some())
    }
}

impl Drop for Shell {
    fn drop(&mut self) {
        if let Ok(mut targets) = self.targets.lock() {
            targets.remove(&self.slot);
        }
        self.pty.take();
        self.writer.take();
        if let Some(reader) = self.reader.take() {
            let _ = reader.join();
        }
        if let Ok(paths) = self.temp_files.lock() {
            for path in paths.iter() {
                let _ = std::fs::remove_file(path);
            }
        }
    }
}

impl Shell {
    fn resize_to_area(&mut self, area: Rect) {
        let cols = terminal_dimension(area.w, self.cell_size.w, 2);
        let rows = terminal_dimension(area.h, self.cell_size.h, 1);
        if (cols, rows) == (self.cols, self.rows) {
            return;
        }
        let Ok(mut vt) = self.vt.lock() else {
            return;
        };
        vt.resize(cols, rows);
        drop(vt);
        let px_w = pixel_dimension(area.w);
        let px_h = pixel_dimension(area.h);
        if let Some(pty) = &self.pty {
            let _ = pty.resize(cols, rows, px_w, px_h);
        }
        self.cols = cols;
        self.rows = rows;
        self.selection_start = None;
        self.selection_end = None;
        if let Ok(mut view) = self.view.lock() {
            view.selection = None;
        }
    }

    fn launch(&mut self, cols: u16, rows: u16, px_w: u16, px_h: u16) -> Result<(), String> {
        let Some(mut options) = self.spawn.take() else {
            return Ok(());
        };
        options.env.remove(OsStr::new("TERM_PANE"));
        options.env.remove(OsStr::new("TERM_SOCKET"));
        options.env.insert(
            OsString::from("TERM_PANE"),
            OsString::from(self.slot.to_string()),
        );
        if let Some(socket) = std::env::var_os("TERM_SOCKET") {
            options.env.insert(OsString::from("TERM_SOCKET"), socket);
        }
        options.cols = cols;
        options.rows = rows;
        options.px_w = px_w;
        options.px_h = px_h;
        let pty = Pty::spawn(&options).map_err(|error| error.to_string())?;
        let reader = pty.reader().map_err(|error| error.to_string())?;
        let writer = Arc::new(Mutex::new(pty.reader().map_err(|error| error.to_string())?));
        for bytes in std::mem::take(&mut self.pending_input).chunks(4096) {
            writer
                .lock()
                .map_err(|_| "shell writer poisoned")?
                .write_all(bytes)
                .map_err(|error| error.to_string())?;
        }
        self.targets
            .lock()
            .map_err(|_| "shell targets poisoned")?
            .insert(
                self.slot,
                ShellTarget {
                    writer: Arc::downgrade(&writer),
                    vt: Arc::downgrade(&self.vt),
                    paste_to_file: self.paste_to_file,
                    private_dir: self.private_dir.clone(),
                    temp_files: self.temp_files.clone(),
                },
            );
        self.reader = Some(start_reader(
            reader,
            self.vt.clone(),
            self.signals.clone(),
            self.waker.clone(),
        ));
        self.pty = Some(pty);
        self.writer = Some(writer);
        Ok(())
    }

    fn key(&mut self, key: KeyEvent) -> Handled {
        self.ignore_next_text = false;
        if !key.pressed {
            return Handled::Yes;
        }
        let app_cursor = self
            .vt
            .lock()
            .map(|vt| vt.modes().application_cursor)
            .unwrap_or(false);
        let bytes = match key.key {
            Key::Char(_) if key.mods.contains(Mods::CTRL | Mods::ALT) => return Handled::No,
            Key::Char(ch) if key.mods.contains(Mods::CTRL) => control_byte(ch),
            Key::Char(ch) if key.mods.contains(Mods::ALT) => {
                self.write_alt_char(ch);
                return Handled::Yes;
            }
            Key::Char(_) => {
                return Handled::Yes;
            }
            Key::Named(NamedKey::Space) if key.mods.contains(Mods::CTRL) => Some(vec![0]),
            Key::Named(NamedKey::Space) if key.mods.contains(Mods::ALT) => {
                self.write_alt_char(' ');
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

    fn write_text(&mut self, text: &str) -> Handled {
        self.write(text.as_bytes());
        Handled::Yes
    }

    fn write_paste(&mut self, text: &str, cx: &mut Ctx) -> Handled {
        let bracketed = self.vt.lock().is_ok_and(|vt| vt.modes().bracketed_paste);
        match paste_bytes(
            text,
            self.paste_to_file,
            bracketed,
            self.private_dir.as_deref(),
            &self.temp_files,
        ) {
            Ok(bytes) => self.write(&bytes),
            Err(error) => cx.effect(Effect::Notify {
                title: "term".into(),
                body: error,
                slot: cx.slot,
            }),
        }
        Handled::Yes
    }

    fn write_alt_char(&mut self, ch: char) {
        let mut bytes = Vec::with_capacity(ch.len_utf8() + 1);
        bytes.push(0x1b);
        let mut utf8 = [0; 4];
        bytes.extend_from_slice(ch.encode_utf8(&mut utf8).as_bytes());
        self.write(&bytes);
        self.ignore_next_text = true;
    }

    fn write(&mut self, bytes: &[u8]) {
        if let Some(writer) = &self.writer {
            if let Ok(mut writer) = writer.lock() {
                let _ = writer.write_all(bytes);
            }
        } else if self.spawn.is_some() {
            self.pending_input.extend_from_slice(bytes);
        }
        self.damaged = true;
    }

    fn mouse(&mut self, mouse: term_core::MouseEvent, cx: &mut Ctx) -> Handled {
        match mouse.kind {
            MouseKind::Wheel { dy, unit, .. } => {
                let lines = match unit {
                    ScrollUnit::Lines => dy,
                    ScrollUnit::Pixels => dy / self.cell_size.h,
                };
                self.scroll_remainder += lines;
                let whole_lines = self.scroll_remainder.trunc() as i32;
                self.scroll_remainder -= whole_lines as f32;
                if whole_lines != 0 {
                    self.clear_selection();
                    if let Ok(mut vt) = self.vt.lock() {
                        vt.scroll(-whole_lines);
                    }
                    self.damaged = true;
                }
                Handled::Yes
            }
            MouseKind::Down(MouseButton::Left) => {
                let position = self.cell_position(mouse.pos);
                self.selection_start = Some(position);
                self.selection_end = None;
                if let Ok(mut view) = self.view.lock() {
                    view.selection = None;
                }
                self.damaged = true;
                Handled::Yes
            }
            MouseKind::Move if self.selection_start.is_some() => {
                self.selection_end = Some(self.cell_position(mouse.pos));
                self.damaged = true;
                Handled::Yes
            }
            MouseKind::Up(MouseButton::Left) if self.selection_start.is_some() => {
                let end = self.cell_position(mouse.pos);
                if self.selection_start == Some(end) {
                    self.clear_selection();
                    self.damaged = true;
                    return Handled::Yes;
                }
                self.selection_end = Some(end);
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
        let col = (pos.x / self.cell_size.w).floor().max(0.0) as usize;
        let row = (pos.y / self.cell_size.h).floor().max(0.0) as usize;
        (col, row)
    }

    fn clear_selection(&mut self) {
        self.selection_start = None;
        self.selection_end = None;
        if let Ok(mut view) = self.view.lock() {
            view.selection = None;
        }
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
        let mut lines = Vec::new();
        for (row, first_col, last_col) in selection_ranges(&grid, start, end) {
            let mut line = String::new();
            for col in first_col..=last_col {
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
        for (row, first_col, last_col) in selection_ranges(grid, start, end) {
            for col in first_col..=last_col {
                if let Some(cell) = grid.cells.get_mut(row * usize::from(grid.cols) + col) {
                    cell.bg = selection_color;
                }
            }
        }
    }
}

fn selection_ranges(
    grid: &CellGrid,
    start: (usize, usize),
    end: (usize, usize),
) -> Vec<(usize, usize, usize)> {
    let cols = usize::from(grid.cols);
    let rows = usize::from(grid.rows);
    if cols == 0 || rows == 0 {
        return Vec::new();
    }
    let normalize = |(col, row): (usize, usize)| {
        let row = row.min(rows - 1);
        let mut col = col.min(cols - 1);
        let cell = &grid.cells[row * cols + col];
        if cell.attrs.contains(CellAttrs::WIDE_SPACER) && col > 0 {
            col -= 1;
        }
        (col, row)
    };
    let start = normalize(start);
    let end = normalize(end);
    let (first, last) = if start <= end {
        (start, end)
    } else {
        (end, start)
    };
    (first.1..=last.1)
        .map(|row| {
            let first_col = if row == first.1 { first.0 } else { 0 };
            let mut last_col = if row == last.1 { last.0 } else { cols - 1 };
            let last_cell = &grid.cells[row * cols + last_col];
            if last_cell.attrs.contains(CellAttrs::WIDE) && last_col + 1 < cols {
                last_col += 1;
            }
            (row, first_col, last_col)
        })
        .collect()
}

fn terminal_dimension(extent: f32, cell: f32, min: u16) -> u16 {
    if !extent.is_finite() || extent <= 0.0 || !cell.is_finite() || cell <= 0.0 {
        return min;
    }
    (extent / cell)
        .floor()
        .clamp(f32::from(min), f32::from(u16::MAX)) as u16
}

fn pixel_dimension(extent: f32) -> u16 {
    if !extent.is_finite() || extent <= 0.0 {
        return 0;
    }
    extent.round().clamp(1.0, f32::from(u16::MAX)) as u16
}

fn cell_dimension(value: &serde_json::Value, key: &str) -> Option<f32> {
    value
        .get(key)
        .and_then(serde_json::Value::as_f64)
        .filter(|v| v.is_finite() && *v > 0.0)
        .map(|v| (v as f32).clamp(1.0, f32::from(u16::MAX)))
}

fn configured_cell_size(config: &serde_json::Value) -> Size {
    Size::new(
        cell_dimension(config, "cell_width").unwrap_or(8.0),
        cell_dimension(config, "cell_height").unwrap_or(16.0),
    )
}

fn parsed_cell_size(payload: &serde_json::Value) -> Option<Size> {
    Some(Size::new(
        cell_dimension(payload, "cell_width")?,
        cell_dimension(payload, "cell_height")?,
    ))
}

fn send_to_target(target: &ShellTarget, text: &str, submit: bool) -> Result<(), String> {
    let writer = target
        .writer
        .upgrade()
        .ok_or_else(|| "shell slot is not running".to_owned())?;
    let vt = target
        .vt
        .upgrade()
        .ok_or_else(|| "shell slot is not running".to_owned())?;
    let bracketed = vt
        .lock()
        .map_err(|_| "shell terminal poisoned")?
        .modes()
        .bracketed_paste;
    let mut bytes = paste_bytes(
        text,
        target.paste_to_file,
        bracketed,
        target.private_dir.as_deref(),
        &target.temp_files,
    )?;
    if submit {
        bytes.push(b'\r');
    }
    writer
        .lock()
        .map_err(|_| "shell writer poisoned")?
        .write_all(&bytes)
        .map_err(|error| error.to_string())
}

fn paste_bytes(
    text: &str,
    paste_to_file: usize,
    bracketed: bool,
    private_dir: Option<&std::path::Path>,
    temp_files: &Mutex<Vec<PathBuf>>,
) -> Result<Vec<u8>, String> {
    let path = if text.len() > paste_to_file {
        let path = create_paste_file(text, private_dir).map_err(|error| error.to_string())?;
        match temp_files.lock() {
            Ok(mut files) => files.push(path.clone()),
            Err(_) => {
                let _ = std::fs::remove_file(path);
                return Err("shell temp files poisoned".into());
            }
        }
        Some(path)
    } else {
        None
    };
    let mut payload = path
        .as_ref()
        .map(|path| path.to_string_lossy().as_bytes().to_vec())
        .unwrap_or_else(|| text.as_bytes().to_vec());
    if bracketed && path.is_none() {
        payload = String::from_utf8_lossy(&payload)
            .chars()
            .filter(|ch| matches!(ch, '\n' | '\t') || !ch.is_control())
            .collect::<String>()
            .into_bytes();
    }
    let mut bytes = Vec::with_capacity(payload.len() + if bracketed { 12 } else { 0 });
    if bracketed {
        bytes.extend_from_slice(b"\x1b[200~");
    }
    bytes.extend_from_slice(&payload);
    if bracketed {
        bytes.extend_from_slice(b"\x1b[201~");
    }
    Ok(bytes)
}

fn create_paste_file(
    text: &str,
    private_dir: Option<&std::path::Path>,
) -> std::io::Result<PathBuf> {
    term_pty::private_file(private_dir, "term-paste", text.as_bytes())
}

fn paste_to_file_limit(config: &serde_json::Value) -> usize {
    config
        .get("paste_to_file")
        .and_then(serde_json::Value::as_u64)
        .and_then(|value| usize::try_from(value).ok())
        .unwrap_or(DEFAULT_PASTE_TO_FILE)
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
    if let Some(cwd) = config.get("cwd").and_then(serde_json::Value::as_str) {
        options.cwd = Some(PathBuf::from(cwd));
    }
    if let Some(env) = config.get("env").and_then(serde_json::Value::as_object) {
        for (key, value) in env {
            if let Some(value) = value.as_str() {
                options
                    .env
                    .insert(OsString::from(key), OsString::from(value));
            }
        }
    }
    options
}

fn make_shell(
    config: &serde_json::Value,
    slot: u64,
    active: Arc<Mutex<Option<Weak<Mutex<ViewState>>>>>,
    targets: ShellTargets,
    private_dir: Option<PathBuf>,
    waker: term_core::Waker,
) -> Shell {
    let vt = Arc::new(Mutex::new(Vt::new(80, 24, 10_000)));
    Shell {
        slot,
        targets,
        pty: None,
        writer: None,
        reader: None,
        spawn: Some(spawn_options(config)),
        pending_input: Vec::new(),
        signals: Arc::new(Mutex::new(VecDeque::new())),
        vt,
        waker,
        view: Arc::new(Mutex::new(ViewState::default())),
        active,
        paste_to_file: paste_to_file_limit(config),
        private_dir,
        temp_files: Arc::new(Mutex::new(Vec::new())),
        selection_start: None,
        selection_end: None,
        ignore_next_text: false,
        scroll_remainder: 0.0,
        cell_size: configured_cell_size(config),
        last_area: None,
        cols: 80,
        rows: 24,
        damaged: true,
    }
}

fn start_reader(
    mut reader: std::fs::File,
    vt: Arc<Mutex<Vt>>,
    signals: Arc<Mutex<VecDeque<ShellSignal>>>,
    waker: term_core::Waker,
) -> JoinHandle<()> {
    thread::spawn(move || {
        let mut bytes = [0u8; 4096];
        let mut last_title = None;
        loop {
            match reader.read(&mut bytes) {
                Ok(0) => break,
                Ok(len) => {
                    let (replies, title) = if let Ok(mut terminal) = vt.lock() {
                        terminal.feed(&bytes[..len]);
                        (terminal.take_replies(), terminal.title())
                    } else {
                        (Vec::new(), None)
                    };
                    if title != last_title {
                        if (title.is_some() || last_title.is_some())
                            && let Ok(mut signals) = signals.lock()
                        {
                            signals
                                .push_back(ShellSignal::Title(title.clone().unwrap_or_default()));
                        }
                        last_title = title;
                    }
                    if !replies.is_empty() && reader.write_all(&replies).is_err() {
                        break;
                    }
                    waker.wake();
                }
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(_) => break,
            }
        }
        if let Ok(mut signals) = signals.lock() {
            signals.push_back(ShellSignal::Exited);
        }
        waker.wake();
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
    use term_core::{BusEvent, MouseEvent, SlotId, Waker};

    fn options(script: &str) -> serde_json::Value {
        serde_json::json!({
            "program": "sh",
            "args": ["-c", script],
            "cell_width": 1.0,
            "cell_height": 1.0
        })
    }

    fn shell(script: &str) -> Shell {
        shell_with(&options(script), 1, ShellTargets::default())
    }

    fn shell_with(config: &serde_json::Value, slot: u64, targets: ShellTargets) -> Shell {
        shell_with_dir(config, slot, targets, None)
    }

    fn shell_with_dir(
        config: &serde_json::Value,
        slot: u64,
        targets: ShellTargets,
        private_dir: Option<PathBuf>,
    ) -> Shell {
        make_shell(
            config,
            slot,
            Arc::new(Mutex::new(None)),
            targets,
            private_dir,
            Waker::new(|| {}),
        )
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

    fn vt_text(shell: &Shell) -> String {
        let Ok(vt) = shell.vt.lock() else {
            return String::new();
        };
        let palette = Palette {
            fg: Color::TRANSPARENT,
            bg: Color::TRANSPARENT,
            cursor: Color::TRANSPARENT,
            ansi: [Color::TRANSPARENT; 16],
        };
        let grid = vt.grid(&palette);
        grid.cells
            .chunks(usize::from(grid.cols))
            .map(|row| row.iter().map(|cell| cell.ch).collect::<String>())
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn wait_vt_text(shell: &Shell, needle: &str) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while !vt_text(shell).contains(needle) {
            assert!(
                Instant::now() < deadline,
                "timed out waiting for {needle:?}"
            );
            thread::sleep(Duration::from_millis(10));
        }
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

    fn component(
        module: &mut ShellModule,
        slot: u64,
        config: &serde_json::Value,
    ) -> Box<dyn Component> {
        let mut cx = Ctx::new(Some(SlotId(slot)), false, Waker::new(|| {}));
        module.create("shell", config, &mut cx).unwrap()
    }

    fn component_text(component: &mut dyn Component, theme: &Theme) -> String {
        let mut scene = Scene::default();
        component.draw(area(), &mut scene, theme);
        text(&scene)
    }

    fn wait_component_text(component: &mut dyn Component, theme: &Theme, needle: &str) -> String {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let contents = component_text(component, theme);
            if contents.contains(needle) {
                return contents;
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting for {needle:?}"
            );
            thread::sleep(Duration::from_millis(10));
        }
    }

    fn send(module: &mut ShellModule, slot: u64, text: &str) -> Result<(), String> {
        let cmd = Command::new("shell.send", vec![slot.to_string(), text.to_owned()]);
        module.command(&cmd, &mut Ctx::new(None, false, Waker::new(|| {})))
    }

    fn send_submit(module: &mut ShellModule, slot: u64, text: &str) -> Result<(), String> {
        let cmd = Command::new(
            "shell.send",
            vec!["--submit".into(), slot.to_string(), text.to_owned()],
        );
        module.command(&cmd, &mut Ctx::new(None, false, Waker::new(|| {})))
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
    fn shell_exports_its_slot_to_the_child_process() {
        let theme = Theme::default();
        let mut module = ShellModule::default();
        let mut config = options("printf %s \"$TERM_PANE\"; sleep 1");
        config["env"] = serde_json::json!({"TERM_PANE": "999", "TERM_SOCKET": "injected"});
        let mut shell = component(&mut module, 41, &config);
        wait_component_text(shell.as_mut(), &theme, "41");
    }

    #[test]
    fn term_socket_env_child() {
        let Some(expected) = std::env::var_os("TERM_SOCKET_TEST_EXPECTED") else {
            return;
        };
        let theme = Theme::default();
        let mut config = options("printf %s \"$TERM_SOCKET\"; sleep 1");
        config["env"] = serde_json::json!({"TERM_SOCKET": "injected"});
        let mut shell = shell_with(&config, 42, ShellTargets::default());
        wait_scene(&mut shell, &theme, expected.to_str().unwrap());
    }

    #[test]
    fn shell_exports_term_socket_from_process_environment() {
        let expected =
            std::env::temp_dir().join(format!("term-socket-test-{}", std::process::id()));
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "tests::term_socket_env_child"])
            .env("TERM_SOCKET", &expected)
            .env("TERM_SOCKET_TEST_EXPECTED", &expected)
            .status()
            .unwrap();
        assert!(status.success());
    }

    #[test]
    fn term_socket_env_not_injected_child() {
        if std::env::var_os("TERM_SOCKET_TEST_ABSENT").is_none() {
            return;
        }
        let theme = Theme::default();
        let config = serde_json::json!({
            "program": "sh",
            "args": ["-c", "printf '%s|%s' \"$TERM_PANE\" \"${TERM_SOCKET-unset}\"; sleep 0.1"],
            "env": {"TERM_PANE": "999", "TERM_SOCKET": "injected"}
        });
        let mut shell = shell_with(&config, 43, ShellTargets::default());
        wait_scene(&mut shell, &theme, "43|unset");
    }

    #[test]
    fn shell_does_not_export_term_socket_from_instance_config() {
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "tests::term_socket_env_not_injected_child"])
            .env_remove("TERM_SOCKET")
            .env("TERM_SOCKET_TEST_ABSENT", "1")
            .status()
            .unwrap();
        assert!(status.success());
    }

    #[test]
    fn shell_send_writes_only_to_the_requested_pty() {
        let theme = Theme::default();
        let mut module = ShellModule::default();
        let config = options("stty raw -echo; printf READY; cat -v");
        let mut first = component(&mut module, 51, &config);
        let mut second = component(&mut module, 52, &config);
        wait_component_text(first.as_mut(), &theme, "READY");
        wait_component_text(second.as_mut(), &theme, "READY");

        send(&mut module, 52, "to-second").unwrap();
        wait_component_text(second.as_mut(), &theme, "to-second");
        assert!(!component_text(first.as_mut(), &theme).contains("to-second"));
    }

    #[test]
    fn shell_send_uses_bracketed_paste_when_enabled() {
        let theme = Theme::default();
        let mut module = ShellModule::default();
        let config = options("stty raw -echo; printf '\\033[?2004hREADY'; cat -v");
        let mut shell = component(&mut module, 53, &config);
        wait_component_text(shell.as_mut(), &theme, "READY");
        send(&mut module, 53, "message").unwrap();
        wait_component_text(shell.as_mut(), &theme, "^[[200~message^[[201~");
    }

    #[test]
    fn shell_send_joins_text_arguments_with_spaces() {
        let theme = Theme::default();
        let mut module = ShellModule::default();
        let config = options("stty raw -echo; printf READY; cat -v");
        let mut shell = component(&mut module, 56, &config);
        wait_component_text(shell.as_mut(), &theme, "READY");
        let cmd = Command::new(
            "shell.send",
            vec!["56".into(), "hello".into(), "from".into(), "agent".into()],
        );
        module
            .command(&cmd, &mut Ctx::new(None, false, Waker::new(|| {})))
            .unwrap();
        wait_component_text(shell.as_mut(), &theme, "hello from agent");
    }

    #[test]
    fn shell_send_strips_escape_controls_inside_bracketed_paste() {
        let theme = Theme::default();
        let mut module = ShellModule::default();
        let config = options("stty raw -echo; printf '\\033[?2004hREADY'; cat -v");
        let mut shell = component(&mut module, 54, &config);
        wait_component_text(shell.as_mut(), &theme, "READY");
        send(&mut module, 54, "before\r\u{7f}\u{9b}[201~after").unwrap();
        let contents = wait_component_text(shell.as_mut(), &theme, "before[201~after");
        assert!(!contents.contains("before^M^?"));
        assert!(!contents.contains("before^[[201~after"));
        assert!(contents.contains("^[[200~before[201~after^[[201~"));
    }

    #[test]
    fn clipboard_paste_strips_escape_controls_inside_bracketed_paste() {
        let theme = Theme::default();
        let mut shell = shell("stty raw -echo; printf '\\033[?2004hREADY'; cat -v");
        wait_scene(&mut shell, &theme, "READY");
        let mut cx = Ctx::new(None, true, Waker::new(|| {}));
        shell.on_event(&Event::Paste("before\x1b[201~after".into()), &mut cx);
        let contents = wait_scene(&mut shell, &theme, "before[201~after");
        assert!(!text(&contents).contains("before^[[201~after"));
        assert!(text(&contents).contains("^[[200~before[201~after^[[201~"));
    }

    #[test]
    fn clipboard_paste_failure_notifies_the_panel() {
        let occupied =
            std::env::temp_dir().join(format!("term-paste-occupied-{}", std::process::id()));
        std::fs::write(&occupied, b"file").unwrap();
        let mut config = options("sleep 1");
        config["paste_to_file"] = serde_json::json!(0);
        let mut shell =
            shell_with_dir(&config, 88, ShellTargets::default(), Some(occupied.clone()));
        let mut cx = Ctx::new(Some(SlotId(88)), true, Waker::new(|| {}));
        shell.on_event(&Event::Paste("large".into()), &mut cx);
        assert!(matches!(
            cx.take_effects().as_slice(),
            [Effect::Notify {
                title,
                body,
                slot: Some(SlotId(88))
            }] if title == "term" && !body.is_empty()
        ));
        assert!(shell.pending_input.is_empty());
        std::fs::remove_file(occupied).unwrap();
    }

    #[test]
    fn shell_send_submit_appends_a_carriage_return() {
        let theme = Theme::default();
        let mut module = ShellModule::default();
        let config = options("stty raw -echo; printf READY; cat -v");
        let mut shell = component(&mut module, 55, &config);
        wait_component_text(shell.as_mut(), &theme, "READY");
        send_submit(&mut module, 55, "message").unwrap();
        wait_component_text(shell.as_mut(), &theme, "message^M");
    }

    #[test]
    fn shell_send_rejects_an_unknown_slot() {
        let mut module = ShellModule::default();
        assert!(send(&mut module, 999, "message").is_err());
    }

    #[test]
    fn large_shell_send_pastes_a_private_file_path() {
        let theme = Theme::default();
        let mut module = ShellModule::default();
        let mut config = options("stty raw -echo; printf READY; cat -v");
        config["paste_to_file"] = serde_json::json!(4);
        let private_dir =
            std::env::temp_dir().join(format!("term-shell-paste-test-{}", std::process::id()));
        module.private_dir = Some(private_dir.clone());
        let mut shell = component(&mut module, 61, &config);
        wait_component_text(shell.as_mut(), &theme, "READY");
        send(&mut module, 61, "large message").unwrap();
        let contents = wait_component_text(shell.as_mut(), &theme, "term-paste-");
        let path = module
            .targets
            .lock()
            .unwrap()
            .get(&61)
            .unwrap()
            .temp_files
            .lock()
            .unwrap()[0]
            .clone();
        assert!(contents.replace('\n', "").contains(path.to_str().unwrap()));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "large message");
        drop(shell);
        assert!(!path.exists());
        std::fs::remove_dir(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn mouse_selection_copies_selected_cells() {
        let theme = Theme::default();
        let mut shell = shell("printf abc; sleep 1");
        wait_scene(&mut shell, &theme, "abc");
        let mut cx = Ctx::new(None, true, Waker::new(|| {}));
        for (pos, kind) in [
            (Point::new(0.1, 0.1), MouseKind::Down(MouseButton::Left)),
            (Point::new(2.1, 0.1), MouseKind::Move),
            (Point::new(2.1, 0.1), MouseKind::Up(MouseButton::Left)),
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
    fn selection_is_linear_across_lines_and_click_does_not_copy() {
        let theme = Theme::default();
        let mut shell = shell("printf 'abc\\r\\ndef'; sleep 1");
        wait_scene(&mut shell, &theme, "def");
        let mut cx = Ctx::new(None, true, Waker::new(|| {}));
        for (pos, kind) in [
            (Point::new(1.1, 0.1), MouseKind::Down(MouseButton::Left)),
            (Point::new(1.1, 1.1), MouseKind::Move),
            (Point::new(1.1, 1.1), MouseKind::Up(MouseButton::Left)),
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
        assert_eq!(
            cx.take_effects(),
            [Effect::CopyToClipboard("bc\nde".into())]
        );
        let palette = Palette {
            fg: Color::TRANSPARENT,
            bg: Color::TRANSPARENT,
            cursor: Color::TRANSPARENT,
            ansi: [Color::TRANSPARENT; 16],
        };
        let mut grid = shell.vt.lock().unwrap().grid(&palette);
        let selection_color = Color::rgb8(1, 2, 3);
        shell.apply_selection(&mut grid, selection_color);
        assert_eq!(grid.cells[1].bg, selection_color);
        let second_row = usize::from(grid.cols);
        assert_eq!(grid.cells[second_row].bg, selection_color);
        assert_ne!(grid.cells[second_row + 2].bg, selection_color);

        shell.on_event(
            &Event::Mouse(MouseEvent {
                pos: Point::new(5.1, 0.1),
                kind: MouseKind::Down(MouseButton::Left),
                mods: Mods::NONE,
            }),
            &mut cx,
        );
        shell.on_event(
            &Event::Mouse(MouseEvent {
                pos: Point::new(5.1, 0.1),
                kind: MouseKind::Up(MouseButton::Left),
                mods: Mods::NONE,
            }),
            &mut cx,
        );
        assert!(cx.take_effects().is_empty());
        let mut grid = shell.vt.lock().unwrap().grid(&palette);
        shell.apply_selection(&mut grid, selection_color);
        assert_ne!(grid.cells[1].bg, selection_color);
    }

    #[test]
    fn selection_range_keeps_wide_characters_whole() {
        let mut vt = Vt::new(4, 1, 0);
        vt.feed("界a".as_bytes());
        let palette = Palette {
            fg: Color::TRANSPARENT,
            bg: Color::TRANSPARENT,
            cursor: Color::TRANSPARENT,
            ansi: [Color::TRANSPARENT; 16],
        };
        let grid = vt.grid(&palette);
        assert_eq!(selection_ranges(&grid, (1, 0), (1, 0)), [(0, 0, 1)]);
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
        shell.selection_start = Some((0, 0));
        shell.selection_end = Some((1, 0));
        shell.view.lock().unwrap().selection = Some("line".into());
        let mut cx = Ctx::new(None, false, Waker::new(|| {}));
        shell.on_event(
            &Event::Mouse(MouseEvent {
                pos: Point::new(0.0, 0.0),
                kind: MouseKind::Wheel {
                    dx: 0.0,
                    dy: -1.0,
                    unit: ScrollUnit::Lines,
                },
                mods: Mods::NONE,
            }),
            &mut cx,
        );
        let after = scene(&mut shell, &theme);
        assert!(text(&after).contains("line08"));
        assert!(shell.selection_start.is_none());
        assert!(shell.view.lock().unwrap().selection.is_none());
    }

    #[test]
    fn fractional_line_and_pixel_wheels_accumulate() {
        let theme = Theme::default();
        let mut lines_shell = shell(
            "i=1; while [ $i -le 30 ]; do printf 'line%02d\\r\\n' $i; i=$((i+1)); done; sleep 1",
        );
        wait_scene(&mut lines_shell, &theme, "line30");
        let mut cx = Ctx::new(None, false, Waker::new(|| {}));
        for unit in [ScrollUnit::Lines, ScrollUnit::Lines] {
            lines_shell.on_event(
                &Event::Mouse(MouseEvent {
                    pos: Point::new(0.0, 0.0),
                    kind: MouseKind::Wheel {
                        dx: 0.0,
                        dy: -0.5,
                        unit,
                    },
                    mods: Mods::NONE,
                }),
                &mut cx,
            );
        }
        assert!(text(&scene(&mut lines_shell, &theme)).contains("line08"));

        let mut shell = shell(
            "i=1; while [ $i -le 30 ]; do printf 'line%02d\\r\\n' $i; i=$((i+1)); done; sleep 1",
        );
        wait_scene(&mut shell, &theme, "line30");
        for _ in 0..2 {
            shell.on_event(
                &Event::Mouse(MouseEvent {
                    pos: Point::new(0.0, 0.0),
                    kind: MouseKind::Wheel {
                        dx: 0.0,
                        dy: -0.5,
                        unit: ScrollUnit::Pixels,
                    },
                    mods: Mods::NONE,
                }),
                &mut cx,
            );
        }
        assert!(text(&scene(&mut shell, &theme)).contains("line08"));
    }

    #[test]
    fn paste_uses_bracketed_paste_when_mode_is_enabled() {
        let theme = Theme::default();
        let mut shell = shell("stty raw -echo; printf '\\033[?2004hREADY'; cat -v");
        wait_scene(&mut shell, &theme, "READY");
        assert!(shell.vt.lock().unwrap().modes().bracketed_paste);
        let mut cx = Ctx::new(None, true, Waker::new(|| {}));
        shell.on_event(&Event::Paste("paste".into()), &mut cx);
        wait_scene(&mut shell, &theme, "^[[200~paste^[[201~");
    }

    #[test]
    fn alt_key_is_written_without_a_text_event() {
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
        wait_scene(&mut shell, &theme, "^[x");
    }

    #[test]
    fn alt_text_event_does_not_duplicate_the_key() {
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
        thread::sleep(Duration::from_millis(50));
        assert!(!text(&scene(&mut shell, &theme)).contains("^[xx"));
    }

    #[test]
    fn control_and_alt_space_are_written() {
        let theme = Theme::default();
        let mut shell = shell("stty raw -echo; printf READY; cat -v");
        wait_scene(&mut shell, &theme, "READY");
        let mut cx = Ctx::new(None, true, Waker::new(|| {}));
        for mods in [Mods::CTRL, Mods::ALT] {
            shell.on_event(
                &Event::Key(KeyEvent {
                    key: Key::Named(NamedKey::Space),
                    mods,
                    pressed: true,
                    repeat: false,
                }),
                &mut cx,
            );
        }
        wait_scene(&mut shell, &theme, "^@^[ ");
    }

    #[test]
    fn draw_resizes_the_vt_and_pty_from_configured_cell_size() {
        let theme = Theme::default();
        let mut config =
            options("stty -echo; trap 'stty size' WINCH; stty size; printf READY; sleep 2");
        config["cell_width"] = serde_json::json!(8.0);
        config["cell_height"] = serde_json::json!(12.0);
        let mut shell = shell_with(&config, 1, ShellTargets::default());
        wait_scene(&mut shell, &theme, "READY");
        let mut scene = Scene::default();
        shell.draw(Rect::new(0.0, 0.0, 160.0, 48.0), &mut scene, &theme);
        let Prim::Grid(grid) = &scene.prims[0] else {
            panic!("expected grid scene");
        };
        assert_eq!((grid.cols, grid.rows), (20, 4));
        wait_vt_text(&shell, "4 20");
    }

    #[test]
    fn first_pty_size_matches_the_first_draw_area() {
        let mut config = options("stty -echo; stty size; sleep 1");
        config["cell_width"] = serde_json::json!(8.0);
        config["cell_height"] = serde_json::json!(12.0);
        let mut shell = shell_with(&config, 1, ShellTargets::default());
        assert!(shell.pty.is_none());
        let theme = Theme::default();
        let mut scene = Scene::default();
        shell.draw(Rect::new(0.0, 0.0, 160.0, 48.0), &mut scene, &theme);
        assert_eq!((shell.cols, shell.rows), (20, 4));
        assert!(shell.pty.is_some());
        wait_vt_text(&shell, "4 20");
    }

    #[test]
    fn input_before_first_draw_is_queued_and_written_after_launch() {
        let theme = Theme::default();
        let mut shell = shell("stty raw -echo; printf READY; cat -v");
        assert!(shell.pty.is_none());
        let mut cx = Ctx::new(None, true, Waker::new(|| {}));
        shell.on_event(&Event::Text("queued".into()), &mut cx);
        assert_eq!(shell.pending_input, b"queued");
        wait_scene(&mut shell, &theme, "queued");
        assert!(shell.pending_input.is_empty());
    }

    #[test]
    fn device_status_query_reply_is_written_to_the_pty() {
        let theme = Theme::default();
        let mut shell =
            shell("stty raw -echo; printf '\\033[6n'; dd bs=1 count=6 2>/dev/null | cat -v");
        wait_scene(&mut shell, &theme, "^[[1;1R");
    }

    #[test]
    fn shell_publishes_osc_title_and_pty_exit() {
        let theme = Theme::default();
        let mut config = options("printf '\\033]2;pane title\\007'; sleep 0.1");
        config["title"] = serde_json::json!("initial title");
        let mut module = ShellModule::default();
        let mut create_cx = Ctx::new(Some(SlotId(42)), false, Waker::new(|| {}));
        let mut shell = module.create("shell", &config, &mut create_cx).unwrap();
        let initial_effects = create_cx.take_effects();
        let [Effect::Publish(initial)] = initial_effects.as_slice() else {
            panic!("expected the initial title event");
        };
        assert_eq!(initial.payload["title"], "initial title");
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut events = Vec::new();
        while Instant::now() < deadline {
            let mut scene = Scene::default();
            shell.draw(area(), &mut scene, &theme);
            let mut cx = Ctx::new(Some(SlotId(42)), true, Waker::new(|| {}));
            shell.on_event(
                &Event::Bus(BusEvent {
                    name: "app.sync".into(),
                    payload: serde_json::Value::Null,
                }),
                &mut cx,
            );
            events.extend(
                cx.take_effects()
                    .into_iter()
                    .filter_map(|effect| match effect {
                        Effect::Publish(event) => Some(event),
                        _ => None,
                    }),
            );
            let has_title = events.iter().any(|event| {
                event.name == "pane.title"
                    && event.payload["slot"] == 42
                    && event.payload["title"] == "pane title"
            });
            let has_exit = events
                .iter()
                .any(|event| event.name == "pane.exited" && event.payload["slot"] == 42);
            if has_title && has_exit {
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }
        assert!(events.iter().any(|event| {
            event.name == "pane.title"
                && event.payload["slot"] == 42
                && event.payload["title"] == "pane title"
        }));
        assert_eq!(
            events
                .iter()
                .rfind(|event| event.name == "pane.title")
                .unwrap()
                .payload["title"],
            "pane title"
        );
        assert!(
            events
                .iter()
                .any(|event| { event.name == "pane.exited" && event.payload["slot"] == 42 })
        );
    }

    #[test]
    fn application_cursor_mode_selects_application_sequences() {
        let mut vt = Vt::new(80, 24, 0);
        vt.feed(b"\x1b[?1h");
        assert!(vt.modes().application_cursor);
        assert_eq!(
            named_key_bytes(NamedKey::Up, vt.modes().application_cursor),
            Some(b"\x1bOA".to_vec())
        );
        vt.feed(b"\x1b[?1l");
        assert_eq!(
            named_key_bytes(NamedKey::Up, vt.modes().application_cursor),
            Some(b"\x1b[A".to_vec())
        );
    }

    #[test]
    fn font_changed_doubles_cell_width_and_halves_pty_columns() {
        let mut module = ShellModule::default();
        let mut reg = term_core::Registry::default();
        let name = module.name();
        module.register(&mut reg.for_module(0, name));
        assert!(
            reg.subscribers("font.changed").any(|m| m == 0),
            "ShellModule should subscribe to font.changed"
        );

        let theme = Theme::default();
        let mut config =
            options("stty -echo; trap 'stty size' WINCH; stty size; printf READY; sleep 2");
        config["cell_width"] = serde_json::json!(8.0);
        config["cell_height"] = serde_json::json!(12.0);
        let mut shell = shell_with(&config, 1, ShellTargets::default());
        let area = Rect::new(0.0, 0.0, 160.0, 48.0);
        let mut scene = Scene::default();
        shell.draw(area, &mut scene, &theme);
        wait_vt_text(&shell, "READY");
        wait_vt_text(&shell, "4 20");

        let mut cx = Ctx::new(Some(SlotId(1)), true, Waker::new(|| {}));
        let handled = shell.on_event(
            &Event::Bus(BusEvent {
                name: "font.changed".into(),
                payload: serde_json::json!({ "cell_width": 16.0, "cell_height": 12.0 }),
            }),
            &mut cx,
        );
        assert_eq!(handled, Handled::Yes);
        assert!(shell.damaged());
        wait_vt_text(&shell, "4 10");

        scene.prims.clear();
        shell.draw(area, &mut scene, &theme);
        let Prim::Grid(grid) = &scene.prims[0] else {
            panic!("expected grid scene");
        };
        assert_eq!((grid.cols, grid.rows), (10, 4));
    }
}
