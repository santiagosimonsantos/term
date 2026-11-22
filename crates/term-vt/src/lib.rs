use std::sync::{Arc, Mutex};

use alacritty_terminal::event::{Event, EventListener};
use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::term::{Config, Term, TermMode};
use alacritty_terminal::vte::ansi::{
    Color as VtColor, CursorShape as VtCursorShape, NamedColor, Processor,
};
use term_core::{Cell, CellAttrs, CellGrid, Color, Point, Size};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CursorShape {
    Block,
    HollowBlock,
    Underline,
    Beam,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Modes {
    pub application_cursor: bool,
    pub bracketed_paste: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Palette {
    pub fg: Color,
    pub bg: Color,
    pub cursor: Color,
    pub ansi: [Color; 16],
}

#[derive(Default)]
struct Shared {
    title: Option<String>,
    replies: Vec<u8>,
}

#[derive(Clone, Default)]
struct Listener(Arc<Mutex<Shared>>);

impl EventListener for Listener {
    fn send_event(&self, event: Event) {
        let Ok(mut shared) = self.0.lock() else {
            return;
        };
        match event {
            Event::Title(title) => shared.title = Some(title),
            Event::ResetTitle => shared.title = None,
            Event::PtyWrite(reply) => shared.replies.extend_from_slice(reply.as_bytes()),
            _ => {}
        }
    }
}

#[derive(Clone, Copy)]
struct SizeGrid {
    cols: usize,
    rows: usize,
}

impl Dimensions for SizeGrid {
    fn total_lines(&self) -> usize {
        self.rows
    }

    fn screen_lines(&self) -> usize {
        self.rows
    }

    fn columns(&self) -> usize {
        self.cols
    }
}

pub struct Vt {
    term: Term<Listener>,
    processor: Processor,
    listener: Listener,
    damaged: bool,
    cols: usize,
    rows: usize,
}

impl Vt {
    pub fn new(cols: u16, rows: u16, scrollback: usize) -> Self {
        let cols = usize::from(cols).max(2);
        let rows = usize::from(rows).max(1);
        let dims = SizeGrid { cols, rows };
        let listener = Listener::default();
        let config = Config {
            scrolling_history: scrollback,
            ..Config::default()
        };
        let term = Term::new(config, &dims, listener.clone());
        Self {
            term,
            processor: Processor::new(),
            listener,
            damaged: true,
            cols,
            rows,
        }
    }

    pub fn feed(&mut self, bytes: &[u8]) {
        if !bytes.is_empty() {
            self.processor.advance(&mut self.term, bytes);
            self.damaged = true;
        }
    }

    pub fn resize(&mut self, cols: u16, rows: u16) {
        self.cols = usize::from(cols).max(2);
        self.rows = usize::from(rows).max(1);
        self.term.resize(SizeGrid {
            cols: self.cols,
            rows: self.rows,
        });
        self.damaged = true;
    }

    pub fn scroll(&mut self, lines: i32) {
        self.term.scroll_display(Scroll::Delta(lines));
        self.damaged = true;
    }

    /// The caller sets `origin` and `cell` when integrating the grid.
    pub fn grid(&self, palette: &Palette) -> CellGrid {
        let content = self.term.renderable_content();
        let cells = content
            .display_iter
            .map(|indexed| convert_cell(indexed.cell, palette))
            .collect();
        CellGrid {
            origin: Point::default(),
            cell: Size::default(),
            cols: self.cols as u16,
            rows: self.rows as u16,
            cells,
        }
    }

    pub fn cursor(&self) -> Option<(u16, u16, CursorShape)> {
        let content = self.term.renderable_content();
        let cursor = content.cursor;
        let row = cursor.point.line.0 + content.display_offset as i32;
        if cursor.shape == VtCursorShape::Hidden || !(0..self.rows as i32).contains(&row) {
            return None;
        }
        let shape = match cursor.shape {
            VtCursorShape::Block => CursorShape::Block,
            VtCursorShape::HollowBlock => CursorShape::HollowBlock,
            VtCursorShape::Underline => CursorShape::Underline,
            VtCursorShape::Beam => CursorShape::Beam,
            VtCursorShape::Hidden => return None,
        };
        Some((cursor.point.column.0 as u16, row as u16, shape))
    }

    pub fn modes(&self) -> Modes {
        let mode = self.term.mode();
        Modes {
            application_cursor: mode.contains(TermMode::APP_CURSOR),
            bracketed_paste: mode.contains(TermMode::BRACKETED_PASTE),
        }
    }

    pub fn title(&self) -> Option<String> {
        self.listener.0.lock().ok()?.title.clone()
    }

    pub fn take_replies(&mut self) -> Vec<u8> {
        let Ok(mut shared) = self.listener.0.lock() else {
            return Vec::new();
        };
        std::mem::take(&mut shared.replies)
    }

    pub fn damaged(&self) -> bool {
        self.damaged
    }

    pub fn clear_damage(&mut self) {
        self.damaged = false;
        self.term.reset_damage();
    }
}

fn convert_cell(source: &alacritty_terminal::term::cell::Cell, palette: &Palette) -> Cell {
    let flags = source.flags;
    let mut fg = resolve_color(source.fg, palette);
    let mut bg = resolve_color(source.bg, palette);
    if flags.contains(Flags::INVERSE) {
        std::mem::swap(&mut fg, &mut bg);
    }
    if flags.contains(Flags::DIM) || flags.contains(Flags::DIM_BOLD) {
        fg = fg.with_alpha(0.65);
    }
    let mut attrs = CellAttrs::default();
    if flags.contains(Flags::BOLD) {
        attrs = attrs.union(CellAttrs::BOLD);
    }
    if flags.contains(Flags::ITALIC) {
        attrs = attrs.union(CellAttrs::ITALIC);
    }
    if flags.intersects(Flags::ALL_UNDERLINES) {
        attrs = attrs.union(CellAttrs::UNDERLINE);
    }
    if flags.contains(Flags::STRIKEOUT) {
        attrs = attrs.union(CellAttrs::STRIKE);
    }
    if flags.contains(Flags::DIM) || flags.contains(Flags::DIM_BOLD) {
        attrs = attrs.union(CellAttrs::DIM);
    }
    if flags.contains(Flags::WIDE_CHAR) {
        attrs = attrs.union(CellAttrs::WIDE);
    }
    if flags.contains(Flags::WIDE_CHAR_SPACER) {
        attrs = attrs.union(CellAttrs::WIDE_SPACER);
    }
    let extra = source
        .zerowidth()
        .unwrap_or_default()
        .iter()
        .collect::<String>()
        .into_boxed_str();
    Cell {
        ch: source.c,
        extra,
        fg,
        bg,
        attrs,
    }
}

fn resolve_color(color: VtColor, palette: &Palette) -> Color {
    match color {
        VtColor::Spec(rgb) => Color::rgb8(rgb.r, rgb.g, rgb.b),
        VtColor::Indexed(index) => indexed_color(index, palette),
        VtColor::Named(named) => match named {
            NamedColor::Black => palette.ansi[0],
            NamedColor::Red => palette.ansi[1],
            NamedColor::Green => palette.ansi[2],
            NamedColor::Yellow => palette.ansi[3],
            NamedColor::Blue => palette.ansi[4],
            NamedColor::Magenta => palette.ansi[5],
            NamedColor::Cyan => palette.ansi[6],
            NamedColor::White => palette.ansi[7],
            NamedColor::BrightBlack => palette.ansi[8],
            NamedColor::BrightRed => palette.ansi[9],
            NamedColor::BrightGreen => palette.ansi[10],
            NamedColor::BrightYellow => palette.ansi[11],
            NamedColor::BrightBlue => palette.ansi[12],
            NamedColor::BrightMagenta => palette.ansi[13],
            NamedColor::BrightCyan => palette.ansi[14],
            NamedColor::BrightWhite => palette.ansi[15],
            NamedColor::Foreground => palette.fg,
            NamedColor::Background => palette.bg,
            NamedColor::Cursor => palette.cursor,
            NamedColor::DimBlack => palette.ansi[0].with_alpha(0.65),
            NamedColor::DimRed => palette.ansi[1].with_alpha(0.65),
            NamedColor::DimGreen => palette.ansi[2].with_alpha(0.65),
            NamedColor::DimYellow => palette.ansi[3].with_alpha(0.65),
            NamedColor::DimBlue => palette.ansi[4].with_alpha(0.65),
            NamedColor::DimMagenta => palette.ansi[5].with_alpha(0.65),
            NamedColor::DimCyan => palette.ansi[6].with_alpha(0.65),
            NamedColor::DimWhite => palette.ansi[7].with_alpha(0.65),
            NamedColor::BrightForeground => palette.fg,
            NamedColor::DimForeground => palette.fg.with_alpha(0.65),
        },
    }
}

fn indexed_color(index: u8, palette: &Palette) -> Color {
    if index < 16 {
        return palette.ansi[index as usize];
    }
    if index < 232 {
        let index = usize::from(index - 16);
        let component = |value: usize| {
            if value == 0 {
                0
            } else {
                (55 + value * 40) as u8
            }
        };
        return Color::rgb8(
            component(index / 36),
            component((index / 6) % 6),
            component(index % 6),
        );
    }
    let gray = 8 + (index - 232) * 10;
    Color::rgb8(gray, gray, gray)
}
