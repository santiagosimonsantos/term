/// sRGB with straight alpha, 0.0..=1.0. Values come only from themes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Color {
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub a: f32,
}

impl Color {
    pub const TRANSPARENT: Color = Color {
        r: 0.0,
        g: 0.0,
        b: 0.0,
        a: 0.0,
    };

    /// `#rgb`, `#rrggbb` or `#rrggbbaa`.
    pub fn from_hex(s: &str) -> Option<Color> {
        let h = s.strip_prefix('#')?;
        let nib = |i: usize| u8::from_str_radix(h.get(i..i + 1)?, 16).ok();
        let byte = |i: usize| u8::from_str_radix(h.get(i..i + 2)?, 16).ok();
        let (r, g, b, a) = match h.len() {
            3 => (nib(0)? * 17, nib(1)? * 17, nib(2)? * 17, 255),
            6 => (byte(0)?, byte(2)?, byte(4)?, 255),
            8 => (byte(0)?, byte(2)?, byte(4)?, byte(6)?),
            _ => return None,
        };
        let f = |v: u8| v as f32 / 255.0;
        Some(Color {
            r: f(r),
            g: f(g),
            b: f(b),
            a: f(a),
        })
    }

    /// For computed colors (xterm 256 palette, true color from the PTY), never for literals.
    pub fn rgb8(r: u8, g: u8, b: u8) -> Color {
        let f = |v: u8| v as f32 / 255.0;
        Color {
            r: f(r),
            g: f(g),
            b: f(b),
            a: 1.0,
        }
    }

    pub fn with_alpha(self, a: f32) -> Color {
        Color { a, ..self }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_hex_forms() {
        assert_eq!(Color::from_hex("#fff"), Color::from_hex("#ffffffff"));
        assert_eq!(Color::from_hex("#00000080").unwrap().a, 128.0 / 255.0);
        assert!(Color::from_hex("fff").is_none());
        assert!(Color::from_hex("#ggg").is_none());
        assert!(Color::from_hex("#ffff").is_none());
        assert_eq!(Color::rgb8(255, 0, 17), Color::from_hex("#ff0011").unwrap());
    }
}
