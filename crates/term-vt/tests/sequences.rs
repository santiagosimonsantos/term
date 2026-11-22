use term_core::{CellAttrs, Color};
use term_vt::{CursorShape, Palette, Vt};

fn palette() -> Palette {
    let ansi = std::array::from_fn(|i| Color::rgb8(i as u8, i as u8, i as u8));
    Palette {
        fg: Color::rgb8(240, 241, 242),
        bg: Color::rgb8(10, 11, 12),
        cursor: Color::rgb8(30, 31, 32),
        ansi,
    }
}

fn text(vt: &Vt) -> Vec<String> {
    let grid = vt.grid(&palette());
    grid.cells
        .chunks(usize::from(grid.cols))
        .map(|row| row.iter().map(|cell| cell.ch).collect())
        .collect()
}

#[test]
fn sgr_colors_and_attributes_are_converted() {
    let mut vt = Vt::new(4, 1, 0);
    vt.feed(b"\x1b[1;3;4;9;2mX");
    let cell = &vt.grid(&palette()).cells[0];
    assert_eq!(cell.ch, 'X');
    assert!(cell.attrs.contains(CellAttrs::BOLD));
    assert!(cell.attrs.contains(CellAttrs::ITALIC));
    assert!(cell.attrs.contains(CellAttrs::UNDERLINE));
    assert!(cell.attrs.contains(CellAttrs::STRIKE));
    assert!(cell.attrs.contains(CellAttrs::DIM));
    assert_eq!(cell.fg.a, 0.65);
}

#[test]
fn indexed_and_true_colors_are_resolved() {
    let mut vt = Vt::new(2, 1, 0);
    vt.feed(b"\x1b[38;5;196;48;2;1;2;3mX");
    let cell = &vt.grid(&palette()).cells[0];
    assert_eq!(cell.fg, Color::rgb8(255, 0, 0));
    assert_eq!(cell.bg, Color::rgb8(1, 2, 3));
}

#[test]
fn all_sixteen_ansi_codes_use_the_theme_palette() {
    for index in 0..16 {
        let code = if index < 8 {
            30 + index
        } else {
            90 + index - 8
        };
        let mut vt = Vt::new(1, 1, 0);
        vt.feed(format!("\x1b[{code}mX").as_bytes());
        assert_eq!(
            vt.grid(&palette()).cells[0].fg,
            palette().ansi[index as usize]
        );
    }
}

#[test]
fn default_colors_and_inverse_are_resolved() {
    let mut vt = Vt::new(3, 1, 0);
    vt.feed(b"X\x1b[31;44mY\x1b[39;49mZ");
    let grid = vt.grid(&palette());
    assert_eq!(grid.cells[0].fg, palette().fg);
    assert_eq!(grid.cells[0].bg, palette().bg);
    assert_eq!(grid.cells[2].fg, palette().fg);
    assert_eq!(grid.cells[2].bg, palette().bg);

    let mut vt = Vt::new(1, 1, 0);
    vt.feed(b"\x1b[31;44;7mX");
    let cell = &vt.grid(&palette()).cells[0];
    assert_eq!(cell.fg, palette().ansi[4]);
    assert_eq!(cell.bg, palette().ansi[1]);
}

#[test]
fn grayscale_indices_map_the_entire_xterm_ramp() {
    for index in 232..=255 {
        let gray = 8 + (index - 232) * 10;
        let mut vt = Vt::new(1, 1, 0);
        vt.feed(format!("\x1b[38;5;{index}mX").as_bytes());
        assert_eq!(
            vt.grid(&palette()).cells[0].fg,
            Color::rgb8(gray, gray, gray)
        );
    }
}

#[test]
fn erase_keeps_the_active_background_color() {
    let mut vt = Vt::new(4, 1, 0);
    vt.feed(b"\x1b[41mX\x1b[K");
    let grid = vt.grid(&palette());
    assert!(
        grid.cells[1..]
            .iter()
            .all(|cell| cell.bg == palette().ansi[1])
    );
}

#[test]
fn erase_and_alternate_screen_sequences_work() {
    let mut vt = Vt::new(4, 2, 0);
    vt.feed(b"ABCD\x1b[2;1Hxy\x1b[1;2H\x1b[K");
    assert_eq!(text(&vt), ["A   ", "xy  "]);
    vt.feed(b"\x1b[?1049hALT");
    assert_eq!(text(&vt)[0], " ALT");
    vt.feed(b"\x1b[?1049l");
    assert_eq!(text(&vt), ["A   ", "xy  "]);
}

#[test]
fn alternate_screen_preserves_cell_attributes_and_colors() {
    let mut vt = Vt::new(4, 2, 0);
    vt.feed(b"\x1b[31;1mA\x1b[?1049h\x1b[1;34mB");
    let alt = vt.grid(&palette());
    assert_eq!(alt.cells[1].ch, 'B');
    assert_eq!(alt.cells[1].fg, palette().ansi[4]);
    assert!(alt.cells[1].attrs.contains(CellAttrs::BOLD));
    vt.feed(b"\x1b[?1049l");
    let primary = vt.grid(&palette());
    assert_eq!(primary.cells[0].ch, 'A');
    assert_eq!(primary.cells[0].fg, palette().ansi[1]);
    assert!(primary.cells[0].attrs.contains(CellAttrs::BOLD));
}

#[test]
fn wide_and_combining_characters_keep_cell_metadata() {
    let mut vt = Vt::new(5, 1, 0);
    vt.feed("e\u{301}界".as_bytes());
    let grid = vt.grid(&palette());
    assert_eq!(grid.cells[0].ch, 'e');
    assert_eq!(&*grid.cells[0].extra, "\u{301}");
    assert_eq!(grid.cells[1].ch, '界');
    assert!(grid.cells[1].attrs.contains(CellAttrs::WIDE));
    assert!(grid.cells[2].attrs.contains(CellAttrs::WIDE_SPACER));
}

#[test]
fn resize_reflows_wrapped_lines() {
    let mut vt = Vt::new(4, 3, 4);
    vt.feed(b"\x1b[31;1mabcdefg");
    vt.resize(3, 3);
    assert_eq!(text(&vt), ["def", "g  ", "   "]);
    let grid = vt.grid(&palette());
    assert_eq!(grid.cells[0].fg, palette().ansi[1]);
    assert!(grid.cells[0].attrs.contains(CellAttrs::BOLD));
    vt.scroll(1);
    assert_eq!(text(&vt), ["abc", "def", "g  "]);
    let grid = vt.grid(&palette());
    assert_eq!(grid.cells[0].fg, palette().ansi[1]);
    assert!(grid.cells[0].attrs.contains(CellAttrs::BOLD));
}

#[test]
fn device_status_report_is_queued_for_the_pty() {
    let mut vt = Vt::new(5, 2, 0);
    vt.feed(b"\x1b[6n");
    assert_eq!(vt.take_replies(), b"\x1b[1;1R");
    assert!(vt.take_replies().is_empty());
}

#[test]
fn application_cursor_and_bracketed_paste_modes_are_exposed() {
    let mut vt = Vt::new(5, 2, 0);
    vt.feed(b"\x1b[?1h\x1b[?2004h");
    assert_eq!(
        vt.modes(),
        term_vt::Modes {
            application_cursor: true,
            bracketed_paste: true,
        }
    );
    vt.feed(b"\x1b[?1l\x1b[?2004l");
    assert_eq!(vt.modes(), term_vt::Modes::default());
}

#[test]
fn title_cursor_scroll_and_damage_are_exposed() {
    let mut vt = Vt::new(4, 2, 4);
    assert!(vt.damaged());
    vt.clear_damage();
    assert!(!vt.damaged());
    vt.feed(b"\x1b]0;title\x07hi");
    assert_eq!(vt.title().as_deref(), Some("title"));
    assert_eq!(vt.cursor(), Some((2, 0, CursorShape::Block)));
    vt.feed(b"\r\nmore\r\nlast");
    vt.scroll(1);
    assert!(text(&vt).iter().any(|row| row.contains("hi")));
    assert!(vt.damaged());
}

#[test]
fn cursor_position_tracks_the_scrolled_view_and_hides_outside_it() {
    let mut vt = Vt::new(4, 2, 4);
    vt.feed(b"a\r\nb\r\nc\r\nd\x1b[1;2H");
    vt.scroll(1);
    assert_eq!(vt.cursor(), Some((1, 1, CursorShape::Block)));
    vt.scroll(1);
    assert_eq!(vt.cursor(), None);
}
