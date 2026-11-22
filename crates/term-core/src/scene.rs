use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use crate::color::Color;
use crate::geom::{Point, Rect, Size};

/// What a component draws. Only `term-render` turns it into GPU work,
/// so components are testable by comparing scenes.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Scene {
    pub prims: Vec<Prim>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Prim {
    Rect {
        rect: Rect,
        fill: Color,
        /// Corner radius in logical pixels; 0 = square.
        radius: f32,
        border: Option<Border>,
    },
    Line {
        from: Point,
        to: Point,
        width: f32,
        color: Color,
    },
    /// Free text in pixels (titles, big numbers); single line, no wrapping.
    Text {
        pos: Point,
        text: String,
        style: TextStyle,
    },
    Grid(CellGrid),
    Image {
        rect: Rect,
        image: Image,
        opacity: f32,
    },
    /// Everything until the matching `PopClip` is clipped to `rect` (intersected with outer clips).
    PushClip(Rect),
    PopClip,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Border {
    pub width: f32,
    pub color: Color,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Weight {
    Light,
    #[default]
    Regular,
    Medium,
    Bold,
}

#[derive(Clone, Debug, PartialEq)]
pub struct TextStyle {
    /// `None` = the configured terminal font.
    pub family: Option<String>,
    pub size: f32,
    pub weight: Weight,
    pub italic: bool,
    pub color: Color,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CellAttrs(u16);

impl CellAttrs {
    pub const BOLD: CellAttrs = CellAttrs(1);
    pub const ITALIC: CellAttrs = CellAttrs(2);
    pub const UNDERLINE: CellAttrs = CellAttrs(4);
    pub const STRIKE: CellAttrs = CellAttrs(8);
    pub const DIM: CellAttrs = CellAttrs(16);
    /// First half of a double-width character.
    pub const WIDE: CellAttrs = CellAttrs(32);
    /// Second half of a double-width character; draws nothing.
    pub const WIDE_SPACER: CellAttrs = CellAttrs(64);

    pub const fn union(self, o: CellAttrs) -> CellAttrs {
        CellAttrs(self.0 | o.0)
    }

    pub const fn contains(self, o: CellAttrs) -> bool {
        self.0 & o.0 == o.0
    }
}

/// Colors are already resolved against the theme by whoever builds the grid.
#[derive(Clone, Debug, PartialEq)]
pub struct Cell {
    pub ch: char,
    /// Combining marks / ZWJ sequences that follow `ch`; empty almost always.
    pub extra: Box<str>,
    pub fg: Color,
    pub bg: Color,
    pub attrs: CellAttrs,
}

/// Row-major monospace grid at `origin`, one cell = `cell` pixels.
#[derive(Clone, Debug, PartialEq)]
pub struct CellGrid {
    pub origin: Point,
    pub cell: Size,
    pub cols: u16,
    pub rows: u16,
    pub cells: Vec<Cell>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ImageId(u64);

/// Straight-alpha RGBA8. Cheap to clone; the renderer caches its texture by `id`.
#[derive(Clone, Debug, PartialEq)]
pub struct Image {
    pub id: ImageId,
    pub width: u32,
    pub height: u32,
    pub rgba: Arc<[u8]>,
}

impl Image {
    pub fn new(width: u32, height: u32, rgba: Arc<[u8]>) -> Option<Image> {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        (rgba.len() as u64 == width as u64 * height as u64 * 4).then(|| Image {
            id: ImageId(NEXT.fetch_add(1, Ordering::Relaxed)),
            width,
            height,
            rgba,
        })
    }
}

impl Scene {
    pub fn clear(&mut self) {
        self.prims.clear();
    }

    pub fn push(&mut self, p: Prim) {
        self.prims.push(p);
    }

    pub fn rect(&mut self, rect: Rect, fill: Color) {
        self.push(Prim::Rect {
            rect,
            fill,
            radius: 0.0,
            border: None,
        });
    }

    pub fn text(&mut self, pos: Point, text: impl Into<String>, style: TextStyle) {
        self.push(Prim::Text {
            pos,
            text: text.into(),
            style,
        });
    }

    /// Runs `f` with everything it draws clipped to `rect`.
    pub fn clipped(&mut self, rect: Rect, f: impl FnOnce(&mut Scene)) {
        self.push(Prim::PushClip(rect));
        f(self);
        self.push(Prim::PopClip);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn image_checks_buffer_size_and_gets_unique_ids() {
        assert!(Image::new(2, 2, Arc::from(vec![0u8; 15])).is_none());
        let a = Image::new(2, 2, Arc::from(vec![0u8; 16])).unwrap();
        let b = Image::new(2, 2, Arc::from(vec![0u8; 16])).unwrap();
        assert_ne!(a.id, b.id);
    }

    #[test]
    fn clipped_balances_push_and_pop() {
        let mut s = Scene::default();
        s.clipped(Rect::new(0.0, 0.0, 1.0, 1.0), |s| {
            s.rect(Rect::default(), Color::TRANSPARENT)
        });
        assert!(matches!(s.prims.first(), Some(Prim::PushClip(_))));
        assert!(matches!(s.prims.last(), Some(Prim::PopClip)));
    }
}
