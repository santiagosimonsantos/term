use term_core::color::Color;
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
    assert!(cell.attrs.contains(term_core::scene::CellAttrs::BOLD));
    assert!(cell.attrs.contains(term_core::scene::CellAttrs::ITALIC));
    assert!(cell.attrs.contains(term_core::scene::CellAttrs::UNDERLINE));
    assert!(cell.attrs.contains(term_core::scene::CellAttrs::STRIKE));
    assert!(cell.attrs.contains(term_core::scene::CellAttrs::DIM));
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
fn erase_and_alternate_screen_sequences_work() {
    let mut vt = Vt::new(4, 2, 0);
    vt.feed(b"ABCD\x1b[2;1Hxy\x1b[1;2H\x1b[K");
    assert_eq!(text(&vt), ["A   ", "xy  "]);
    vt.feed(b"\x1b[?1049hALT");
    assert_eq!(text(&vt)[0], "ALT ");
    vt.feed(b"\x1b[?1049l");
    assert_eq!(text(&vt), ["A   ", "xy  "]);
}

#[test]
fn wide_and_combining_characters_keep_cell_metadata() {
    let mut vt = Vt::new(5, 1, 0);
    vt.feed("e\u{301}界".as_bytes());
    let grid = vt.grid(&palette());
    assert_eq!(grid.cells[0].ch, 'e');
    assert_eq!(&*grid.cells[0].extra, "\u{301}");
    assert_eq!(grid.cells[1].ch, '界');
    assert!(
        grid.cells[1]
            .attrs
            .contains(term_core::scene::CellAttrs::WIDE)
    );
    assert!(
        grid.cells[2]
            .attrs
            .contains(term_core::scene::CellAttrs::WIDE_SPACER)
    );
}

#[test]
fn resize_reflows_wrapped_lines() {
    let mut vt = Vt::new(4, 3, 4);
    vt.feed(b"abcdefg");
    vt.resize(3, 3);
    assert_eq!(text(&vt), ["abc", "def", "g  "]);
}

#[test]
fn device_status_report_is_queued_for_the_pty() {
    let mut vt = Vt::new(5, 2, 0);
    vt.feed(b"\x1b[6n");
    assert_eq!(vt.take_replies(), b"\x1b[1;1R");
    assert!(vt.take_replies().is_empty());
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
