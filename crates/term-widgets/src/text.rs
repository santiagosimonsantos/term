use term_core::{Color, Point, Rect, Scene, TextStyle, Weight};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TextMetrics {
    pub cell_width: f32,
    pub cell_height: f32,
}

impl Default for TextMetrics {
    fn default() -> Self {
        Self {
            cell_width: 8.0,
            cell_height: 16.0,
        }
    }
}

impl TextMetrics {
    pub fn new(cell_width: f32, cell_height: f32) -> Self {
        Self {
            cell_width: cell_width.max(1.0),
            cell_height: cell_height.max(1.0),
        }
    }

    pub fn font_size(self) -> f32 {
        (self.cell_height * 0.78).max(1.0)
    }

    pub fn text_width(self, text: &str) -> f32 {
        text.chars().count() as f32 * self.cell_width.max(1.0)
    }
}

pub fn truncate_ellipsis(text: &str, max_width: f32, cell_width: f32) -> String {
    if max_width <= 0.0 || cell_width <= 0.0 {
        return String::new();
    }
    let max_chars = (max_width / cell_width).floor() as usize;
    if max_chars == 0 {
        return String::new();
    }
    let count = text.chars().count();
    if count <= max_chars {
        return text.to_string();
    }
    if max_chars == 1 {
        return "…".to_string();
    }
    let mut out: String = text.chars().take(max_chars - 1).collect();
    out.push('…');
    out
}

pub(crate) fn draw_text_fit(
    scene: &mut Scene,
    pos: Point,
    max_width: f32,
    cell_width: f32,
    text: &str,
    style: TextStyle,
) -> String {
    let fitted = truncate_ellipsis(text, max_width, cell_width);
    if !fitted.is_empty() {
        scene.text(pos, fitted.clone(), style);
    }
    fitted
}

pub(crate) fn text_style(size: f32, weight: Weight, color: Color) -> TextStyle {
    TextStyle {
        family: None,
        size,
        weight,
        italic: false,
        color,
    }
}

pub(crate) fn center_y(area: Rect, text_height: f32) -> f32 {
    area.y + ((area.h - text_height) * 0.5).max(0.0)
}
