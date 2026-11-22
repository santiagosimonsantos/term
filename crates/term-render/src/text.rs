use std::collections::HashMap;
use std::sync::Arc;

use crate::atlas::GlyphBitmap;
use cosmic_text::{
    Attrs, Buffer, CacheKey, Family, FontSystem, Metrics, Shaping, Style, SwashCache, SwashContent,
    Weight as CosmicWeight, Wrap, fontdb,
};
use term_core::{Size, Weight};

#[derive(Clone, Debug, PartialEq)]
pub struct Fonts {
    pub family: String,
    pub size: f32,
    pub line_height: f32,
    pub extra_fonts: Vec<Arc<[u8]>>,
}

impl Default for Fonts {
    fn default() -> Self {
        Self {
            family: "JetBrains Mono".into(),
            size: 13.5,
            line_height: 1.15,
            extra_fonts: Vec::new(),
        }
    }
}

impl Fonts {
    pub fn new(family: impl Into<String>, size: f32, line_height: f32) -> Self {
        Self {
            family: family.into(),
            size,
            line_height,
            extra_fonts: Vec::new(),
        }
    }

    pub fn with_font_bytes(mut self, bytes: impl Into<Arc<[u8]>>) -> Self {
        self.extra_fonts.push(bytes.into());
        self
    }
}

pub(crate) struct TextEngine {
    pub font_system: FontSystem,
    pub swash_cache: SwashCache,
    scratch: Buffer,
    cell_glyphs: HashMap<CellGlyphKey, Option<ShapedCell>>,
    rgba_scratch: Vec<u8>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct CellGlyphKey {
    ch: char,
    bold: bool,
    italic: bool,
    size_bits: u32,
    line_h_bits: u32,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct ShapedCell {
    pub cache_key: CacheKey,
    pub x: i32,
    pub y: i32,
    pub baseline: f32,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct ShapedGlyph {
    pub cache_key: CacheKey,
    pub x: i32,
    pub y: i32,
}

impl TextEngine {
    pub fn new(fonts: &Fonts) -> Self {
        let font_system = build_font_system(fonts);
        let swash_cache = SwashCache::new();
        let mut temp_fs = font_system;
        let scratch = Buffer::new(&mut temp_fs, Metrics::new(fonts.size.max(1.0), 16.0));
        Self {
            font_system: temp_fs,
            swash_cache,
            scratch,
            cell_glyphs: HashMap::new(),
            rgba_scratch: Vec::new(),
        }
    }

    pub fn reset_fonts(&mut self, fonts: &Fonts) {
        self.font_system = build_font_system(fonts);
        self.cell_glyphs.clear();
    }

    pub fn measure_cell(&mut self, fonts: &Fonts) -> Size {
        measure_cell_with(&mut self.font_system, &mut self.scratch, fonts)
    }

    pub fn shape_line(
        &mut self,
        text: &str,
        family: Option<&str>,
        size_px: f32,
        weight: Weight,
        italic: bool,
        out: &mut Vec<ShapedGlyph>,
    ) {
        out.clear();
        if text.is_empty() || size_px <= 0.0 {
            return;
        }
        let metrics = Metrics::new(size_px, (size_px * 1.2).ceil().max(1.0));
        self.scratch.set_metrics(&mut self.font_system, metrics);
        self.scratch.set_wrap(&mut self.font_system, Wrap::None);
        self.scratch.set_size(&mut self.font_system, None, None);
        let mut attrs = Attrs::new()
            .weight(to_cosmic_weight(weight))
            .style(if italic { Style::Italic } else { Style::Normal });
        if let Some(fam) = family {
            attrs = attrs.family(Family::Name(fam));
        } else {
            attrs = attrs.family(Family::Monospace);
        }
        self.scratch
            .set_text(&mut self.font_system, text, &attrs, Shaping::Advanced);
        self.scratch
            .shape_until_scroll(&mut self.font_system, false);

        for run in self.scratch.layout_runs() {
            for glyph in run.glyphs {
                let phys = glyph.physical((0.0, run.line_y), 1.0);
                out.push(ShapedGlyph {
                    cache_key: phys.cache_key,
                    x: phys.x,
                    y: phys.y,
                });
            }
        }
    }

    pub fn shape_cell_char(
        &mut self,
        ch: char,
        family: &str,
        size_px: f32,
        line_h_px: f32,
        bold: bool,
        italic: bool,
    ) -> Option<ShapedCell> {
        let key = CellGlyphKey {
            ch,
            bold,
            italic,
            size_bits: size_px.to_bits(),
            line_h_bits: line_h_px.to_bits(),
        };
        if let Some(cached) = self.cell_glyphs.get(&key) {
            return *cached;
        }
        let mut buf = [0u8; 4];
        let s = ch.encode_utf8(&mut buf);
        let shaped = self.shape_cluster(s, family, size_px, line_h_px, bold, italic);
        self.cell_glyphs.insert(key, shaped);
        shaped
    }

    pub fn shape_cluster(
        &mut self,
        text: &str,
        family: &str,
        size_px: f32,
        line_h_px: f32,
        bold: bool,
        italic: bool,
    ) -> Option<ShapedCell> {
        let metrics = Metrics::new(size_px.max(1.0), line_h_px.max(1.0));
        self.scratch.set_metrics(&mut self.font_system, metrics);
        self.scratch.set_wrap(&mut self.font_system, Wrap::None);
        self.scratch.set_size(&mut self.font_system, None, None);
        let attrs = Attrs::new()
            .family(Family::Name(family))
            .weight(if bold {
                CosmicWeight::BOLD
            } else {
                CosmicWeight::NORMAL
            })
            .style(if italic { Style::Italic } else { Style::Normal });
        self.scratch
            .set_text(&mut self.font_system, text, &attrs, Shaping::Advanced);
        self.scratch
            .shape_until_scroll(&mut self.font_system, false);

        for run in self.scratch.layout_runs() {
            if let Some(glyph) = run.glyphs.first() {
                let phys = glyph.physical((0.0, 0.0), 1.0);
                return Some(ShapedCell {
                    cache_key: phys.cache_key,
                    x: phys.x,
                    y: phys.y,
                    baseline: run.line_y,
                });
            }
        }
        None
    }

    pub fn rasterize(&mut self, cache_key: CacheKey) -> Option<GlyphBitmap<'_>> {
        let img = self
            .swash_cache
            .get_image_uncached(&mut self.font_system, cache_key)?;
        let width = img.placement.width;
        let height = img.placement.height;
        let left = img.placement.left;
        let top = img.placement.top;
        self.rgba_scratch.clear();
        let is_color = match img.content {
            SwashContent::Mask => {
                self.rgba_scratch.reserve(img.data.len() * 4);
                for &cov in &img.data {
                    self.rgba_scratch.extend_from_slice(&[255, 255, 255, cov]);
                }
                false
            }
            SwashContent::Color => {
                self.rgba_scratch.extend_from_slice(&img.data);
                true
            }
            SwashContent::SubpixelMask => {
                self.rgba_scratch.reserve(img.data.len() / 3 * 4);
                for rgb in img.data.as_chunks::<3>().0 {
                    let cov = ((rgb[0] as u16 + rgb[1] as u16 + rgb[2] as u16) / 3) as u8;
                    self.rgba_scratch.extend_from_slice(&[255, 255, 255, cov]);
                }
                false
            }
        };
        Some(GlyphBitmap {
            left,
            top,
            width,
            height,
            is_color,
            rgba: &self.rgba_scratch,
        })
    }
}

pub fn cell_size(fonts: &Fonts) -> Size {
    let mut fs = build_font_system(fonts);
    let mut buf = Buffer::new(&mut fs, Metrics::new(fonts.size.max(1.0), 16.0));
    measure_cell_with(&mut fs, &mut buf, fonts)
}

fn measure_cell_with(fs: &mut FontSystem, buf: &mut Buffer, fonts: &Fonts) -> Size {
    let size = fonts.size.max(1.0);
    let line_h = (size * fonts.line_height.max(0.5)).round().max(1.0);
    buf.set_metrics(fs, Metrics::new(size, line_h));
    buf.set_wrap(fs, Wrap::None);
    buf.set_size(fs, None, None);
    let attrs = Attrs::new().family(Family::Name(&fonts.family));
    buf.set_text(fs, "M", &attrs, Shaping::Basic);
    buf.shape_until_scroll(fs, false);
    let advance = buf
        .layout_runs()
        .next()
        .and_then(|r| r.glyphs.first())
        .map(|g| g.w)
        .filter(|w| *w > 0.0)
        .unwrap_or(size * 0.6);
    Size::new(advance, line_h)
}

fn build_font_system(fonts: &Fonts) -> FontSystem {
    if fonts.extra_fonts.is_empty() {
        FontSystem::new()
    } else {
        let mut db = fontdb::Database::new();
        for data in &fonts.extra_fonts {
            let owned: Arc<dyn AsRef<[u8]> + Send + Sync> = Arc::new(data.to_vec());
            db.load_font_source(fontdb::Source::Binary(owned));
        }
        db.set_monospace_family(&fonts.family);
        FontSystem::new_with_locale_and_db("en-US".into(), db)
    }
}

fn to_cosmic_weight(w: Weight) -> CosmicWeight {
    match w {
        Weight::Light => CosmicWeight::LIGHT,
        Weight::Regular => CosmicWeight::NORMAL,
        Weight::Medium => CosmicWeight::MEDIUM,
        Weight::Bold => CosmicWeight::BOLD,
    }
}
