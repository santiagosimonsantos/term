mod atlas;
mod text;

use std::collections::HashMap;
use std::mem::size_of;
use std::ops::Range;

use atlas::{GlyphAtlas, InsertResult};
use bytemuck::{Pod, Zeroable};
use cosmic_text::CacheKey;
use term_core::{CellAttrs, Color, Image, ImageId, Prim, Rect, Scene, Size};
use text::{ShapedGlyph, TextEngine};
use wgpu::util::DeviceExt;

pub use text::{Fonts, cell_size};

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct ViewportUniform {
    size: [f32; 2],
    _pad: [f32; 2],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct ShapeInstance {
    pos: [f32; 2],
    size: [f32; 2],
    p0: [f32; 2],
    p1: [f32; 2],
    fill: [f32; 4],
    border_color: [f32; 4],
    params: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct GlyphInstance {
    rect: [f32; 4],
    uv: [f32; 4],
    color: [f32; 4],
    is_color: f32,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct ImageInstance {
    rect: [f32; 4],
    opacity: f32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RenderOutcome {
    pub needs_redraw: bool,
}

enum EmitStatus {
    Ok,
    Grew,
    Full,
}

struct BatchOutcome {
    grew: bool,
    needs_redraw: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Scissor([u32; 4]);

enum Batch {
    Shapes(Scissor, Range<u32>),
    Glyphs(Scissor, Range<u32>),
    Image(Scissor, ImageId, u32),
}

struct CachedImage {
    bind_group: wgpu::BindGroup,
    last_frame: u64,
}

pub struct Renderer {
    device: wgpu::Device,
    queue: wgpu::Queue,
    surface_srgb: bool,
    fonts: Fonts,
    text: TextEngine,
    atlas: GlyphAtlas,
    viewport_buf: wgpu::Buffer,
    viewport_bg: wgpu::BindGroup,
    tex_bgl: wgpu::BindGroupLayout,
    image_sampler: wgpu::Sampler,
    shape_pipeline: wgpu::RenderPipeline,
    glyph_pipeline: wgpu::RenderPipeline,
    image_pipeline: wgpu::RenderPipeline,
    shape_buf: wgpu::Buffer,
    glyph_buf: wgpu::Buffer,
    image_buf: wgpu::Buffer,
    shape_cap: usize,
    glyph_cap: usize,
    image_cap: usize,
    shapes: Vec<ShapeInstance>,
    glyphs: Vec<GlyphInstance>,
    images: Vec<ImageInstance>,
    batches: Vec<Batch>,
    clip_stack: Vec<Rect>,
    shaped_line: Vec<ShapedGlyph>,
    image_cache: HashMap<ImageId, CachedImage>,
    frame: u64,
}

impl Renderer {
    pub fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        format: wgpu::TextureFormat,
        fonts: Fonts,
    ) -> Self {
        let tex_bgl = create_tex_bgl(device);
        let atlas = GlyphAtlas::new(device, &tex_bgl, format.is_srgb());
        Self::init_with_atlas(device, queue, format, fonts, tex_bgl, atlas)
    }

    #[cfg(test)]
    fn with_atlas_sizes(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        format: wgpu::TextureFormat,
        fonts: Fonts,
        initial_size: u32,
        max_size: u32,
    ) -> Self {
        let tex_bgl = create_tex_bgl(device);
        let atlas =
            GlyphAtlas::with_sizes(device, &tex_bgl, format.is_srgb(), initial_size, max_size);
        Self::init_with_atlas(device, queue, format, fonts, tex_bgl, atlas)
    }

    fn init_with_atlas(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        format: wgpu::TextureFormat,
        fonts: Fonts,
        tex_bgl: wgpu::BindGroupLayout,
        atlas: GlyphAtlas,
    ) -> Self {
        let surface_srgb = format.is_srgb();
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("term_render_shaders"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shaders.wgsl").into()),
        });

        let viewport_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("viewport_uniform"),
            contents: bytemuck::bytes_of(&ViewportUniform {
                size: [1.0, 1.0],
                _pad: [0.0; 2],
            }),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });
        let viewport_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("viewport_bgl"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });
        let viewport_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("viewport_bg"),
            layout: &viewport_bgl,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: viewport_buf.as_entire_binding(),
            }],
        });

        let shape_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("shape_layout"),
            bind_group_layouts: &[&viewport_bgl],
            push_constant_ranges: &[],
        });
        let tex_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("tex_layout"),
            bind_group_layouts: &[&viewport_bgl, &tex_bgl],
            push_constant_ranges: &[],
        });

        let shape_attrs = [
            wgpu::VertexAttribute {
                offset: 0,
                shader_location: 0,
                format: wgpu::VertexFormat::Float32x2,
            },
            wgpu::VertexAttribute {
                offset: 8,
                shader_location: 1,
                format: wgpu::VertexFormat::Float32x2,
            },
            wgpu::VertexAttribute {
                offset: 16,
                shader_location: 2,
                format: wgpu::VertexFormat::Float32x2,
            },
            wgpu::VertexAttribute {
                offset: 24,
                shader_location: 3,
                format: wgpu::VertexFormat::Float32x2,
            },
            wgpu::VertexAttribute {
                offset: 32,
                shader_location: 4,
                format: wgpu::VertexFormat::Float32x4,
            },
            wgpu::VertexAttribute {
                offset: 48,
                shader_location: 5,
                format: wgpu::VertexFormat::Float32x4,
            },
            wgpu::VertexAttribute {
                offset: 64,
                shader_location: 6,
                format: wgpu::VertexFormat::Float32x4,
            },
        ];
        let shape_pipeline = create_pipeline(
            device,
            &shape_layout,
            &shader,
            "vs_shape",
            "fs_shape",
            size_of::<ShapeInstance>() as u64,
            &shape_attrs,
            format,
        );

        let glyph_attrs = [
            wgpu::VertexAttribute {
                offset: 0,
                shader_location: 0,
                format: wgpu::VertexFormat::Float32x4,
            },
            wgpu::VertexAttribute {
                offset: 16,
                shader_location: 1,
                format: wgpu::VertexFormat::Float32x4,
            },
            wgpu::VertexAttribute {
                offset: 32,
                shader_location: 2,
                format: wgpu::VertexFormat::Float32x4,
            },
            wgpu::VertexAttribute {
                offset: 48,
                shader_location: 3,
                format: wgpu::VertexFormat::Float32,
            },
        ];
        let glyph_pipeline = create_pipeline(
            device,
            &tex_layout,
            &shader,
            "vs_glyph",
            "fs_glyph",
            size_of::<GlyphInstance>() as u64,
            &glyph_attrs,
            format,
        );

        let image_attrs = [
            wgpu::VertexAttribute {
                offset: 0,
                shader_location: 0,
                format: wgpu::VertexFormat::Float32x4,
            },
            wgpu::VertexAttribute {
                offset: 16,
                shader_location: 1,
                format: wgpu::VertexFormat::Float32,
            },
        ];
        let image_pipeline = create_pipeline(
            device,
            &tex_layout,
            &shader,
            "vs_image",
            "fs_image",
            size_of::<ImageInstance>() as u64,
            &image_attrs,
            format,
        );

        let image_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("image_sampler"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });

        let text = TextEngine::new(&fonts);

        let shape_cap = 1024;
        let glyph_cap = 4096;
        let image_cap = 64;

        Self {
            device: device.clone(),
            queue: queue.clone(),
            surface_srgb,
            fonts,
            text,
            atlas,
            viewport_buf,
            viewport_bg,
            tex_bgl,
            image_sampler,
            shape_pipeline,
            glyph_pipeline,
            image_pipeline,
            shape_buf: create_instance_buffer(
                device,
                "shape_buf",
                shape_cap * size_of::<ShapeInstance>(),
            ),
            glyph_buf: create_instance_buffer(
                device,
                "glyph_buf",
                glyph_cap * size_of::<GlyphInstance>(),
            ),
            image_buf: create_instance_buffer(
                device,
                "image_buf",
                image_cap * size_of::<ImageInstance>(),
            ),
            shape_cap,
            glyph_cap,
            image_cap,
            shapes: Vec::new(),
            glyphs: Vec::new(),
            images: Vec::new(),
            batches: Vec::new(),
            clip_stack: Vec::new(),
            shaped_line: Vec::new(),
            image_cache: HashMap::new(),
            frame: 0,
        }
    }

    pub fn set_fonts(&mut self, fonts: Fonts) {
        if self.fonts != fonts {
            self.fonts = fonts;
            self.text.reset_fonts(&self.fonts);
        }
    }

    pub fn cell_size(&mut self) -> Size {
        self.text.measure_cell(&self.fonts)
    }

    pub fn cached_images(&self) -> usize {
        self.image_cache.len()
    }

    pub fn render(
        &mut self,
        scene: &Scene,
        target: &wgpu::TextureView,
        size_px: (u32, u32),
        scale: f32,
    ) -> RenderOutcome {
        if size_px.0 == 0 || size_px.1 == 0 {
            return RenderOutcome::default();
        }
        let scale = scale.max(0.25);
        self.frame += 1;

        self.queue.write_buffer(
            &self.viewport_buf,
            0,
            bytemuck::bytes_of(&ViewportUniform {
                size: [size_px.0 as f32, size_px.1 as f32],
                _pad: [0.0; 2],
            }),
        );

        self.atlas.reset_if_needed(&self.device, &self.tex_bgl);

        let needs_redraw = loop {
            self.shapes.clear();
            self.glyphs.clear();
            self.images.clear();
            self.batches.clear();
            self.clip_stack.clear();
            self.clip_stack
                .push(Rect::new(0.0, 0.0, size_px.0 as f32, size_px.1 as f32));

            let outcome = self.build_batches(scene, size_px, scale);
            if !outcome.grew {
                break outcome.needs_redraw;
            }
        };

        let frame = self.frame;
        self.image_cache
            .retain(|_, v| frame.saturating_sub(v.last_frame) <= 120);

        ensure_capacity(
            &self.device,
            &mut self.shape_buf,
            &mut self.shape_cap,
            self.shapes.len(),
            size_of::<ShapeInstance>(),
            "shape_buf",
        );
        ensure_capacity(
            &self.device,
            &mut self.glyph_buf,
            &mut self.glyph_cap,
            self.glyphs.len(),
            size_of::<GlyphInstance>(),
            "glyph_buf",
        );
        ensure_capacity(
            &self.device,
            &mut self.image_buf,
            &mut self.image_cap,
            self.images.len(),
            size_of::<ImageInstance>(),
            "image_buf",
        );

        if !self.shapes.is_empty() {
            self.queue
                .write_buffer(&self.shape_buf, 0, bytemuck::cast_slice(&self.shapes));
        }
        if !self.glyphs.is_empty() {
            self.queue
                .write_buffer(&self.glyph_buf, 0, bytemuck::cast_slice(&self.glyphs));
        }
        if !self.images.is_empty() {
            self.queue
                .write_buffer(&self.image_buf, 0, bytemuck::cast_slice(&self.images));
        }

        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("term_render_encoder"),
            });
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("term_render_pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: target,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
            });

            for batch in &self.batches {
                match batch {
                    Batch::Shapes(Scissor(s), range) => {
                        pass.set_scissor_rect(s[0], s[1], s[2], s[3]);
                        pass.set_pipeline(&self.shape_pipeline);
                        pass.set_bind_group(0, &self.viewport_bg, &[]);
                        pass.set_vertex_buffer(0, self.shape_buf.slice(..));
                        pass.draw(0..6, range.clone());
                    }
                    Batch::Glyphs(Scissor(s), range) => {
                        pass.set_scissor_rect(s[0], s[1], s[2], s[3]);
                        pass.set_pipeline(&self.glyph_pipeline);
                        pass.set_bind_group(0, &self.viewport_bg, &[]);
                        pass.set_bind_group(1, self.atlas.bind_group(), &[]);
                        pass.set_vertex_buffer(0, self.glyph_buf.slice(..));
                        pass.draw(0..6, range.clone());
                    }
                    Batch::Image(Scissor(s), id, idx) => {
                        if let Some(cached) = self.image_cache.get(id) {
                            pass.set_scissor_rect(s[0], s[1], s[2], s[3]);
                            pass.set_pipeline(&self.image_pipeline);
                            pass.set_bind_group(0, &self.viewport_bg, &[]);
                            pass.set_bind_group(1, &cached.bind_group, &[]);
                            pass.set_vertex_buffer(0, self.image_buf.slice(..));
                            pass.draw(0..6, *idx..(*idx + 1));
                        }
                    }
                }
            }
        }
        self.queue.submit(std::iter::once(encoder.finish()));
        RenderOutcome { needs_redraw }
    }

    fn current_scissor(&self, size_px: (u32, u32)) -> Option<Scissor> {
        let r = self.clip_stack.last()?;
        let x0 = r.x.floor().max(0.0) as u32;
        let y0 = r.y.floor().max(0.0) as u32;
        let x1 = (r.x + r.w).ceil().min(size_px.0 as f32).max(0.0) as u32;
        let y1 = (r.y + r.h).ceil().min(size_px.1 as f32).max(0.0) as u32;
        if x1 <= x0 || y1 <= y0 {
            None
        } else {
            Some(Scissor([x0, y0, x1 - x0, y1 - y0]))
        }
    }

    fn build_batches(&mut self, scene: &Scene, size_px: (u32, u32), scale: f32) -> BatchOutcome {
        let mut needs_redraw = false;
        for prim in &scene.prims {
            match prim {
                Prim::PushClip(rect) => {
                    let scaled = Rect::new(
                        rect.x * scale,
                        rect.y * scale,
                        rect.w * scale,
                        rect.h * scale,
                    );
                    let next = self
                        .clip_stack
                        .last()
                        .map_or(scaled, |top| top.intersect(&scaled));
                    self.clip_stack.push(next);
                }
                Prim::PopClip => {
                    if self.clip_stack.len() > 1 {
                        self.clip_stack.pop();
                    }
                }
                Prim::Rect {
                    rect,
                    fill,
                    radius,
                    border,
                } => {
                    let Some(sc) = self.current_scissor(size_px) else {
                        continue;
                    };
                    let (bw, bc) = match border {
                        Some(b) if b.width > 0.0 && b.color.a > 0.0 => {
                            (b.width * scale, self.to_gpu_color(b.color))
                        }
                        _ => (0.0, [0.0; 4]),
                    };
                    if fill.a <= 0.0 && bw <= 0.0 {
                        continue;
                    }
                    let x = rect.x * scale;
                    let y = rect.y * scale;
                    let w = rect.w * scale;
                    let h = rect.h * scale;
                    if w <= 0.0 || h <= 0.0 {
                        continue;
                    }
                    let pad = 1.0;
                    self.push_shape(
                        sc,
                        ShapeInstance {
                            pos: [x - pad, y - pad],
                            size: [w + pad * 2.0, h + pad * 2.0],
                            p0: [x + w * 0.5, y + h * 0.5],
                            p1: [w * 0.5, h * 0.5],
                            fill: self.to_gpu_color(*fill),
                            border_color: bc,
                            params: [*radius * scale, bw, 0.0, 0.0],
                        },
                    );
                }
                Prim::Line {
                    from,
                    to,
                    width,
                    color,
                } => {
                    let Some(sc) = self.current_scissor(size_px) else {
                        continue;
                    };
                    if color.a <= 0.0 || *width <= 0.0 {
                        continue;
                    }
                    let ax = from.x * scale;
                    let ay = from.y * scale;
                    let bx = to.x * scale;
                    let by = to.y * scale;
                    let hw = (*width * scale) * 0.5;
                    let pad = hw + 1.0;
                    let min_x = ax.min(bx) - pad;
                    let min_y = ay.min(by) - pad;
                    let max_x = ax.max(bx) + pad;
                    let max_y = ay.max(by) + pad;
                    self.push_shape(
                        sc,
                        ShapeInstance {
                            pos: [min_x, min_y],
                            size: [max_x - min_x, max_y - min_y],
                            p0: [ax, ay],
                            p1: [bx, by],
                            fill: self.to_gpu_color(*color),
                            border_color: [0.0; 4],
                            params: [0.0, 0.0, 1.0, hw],
                        },
                    );
                }
                Prim::Text { pos, text, style } => {
                    let Some(sc) = self.current_scissor(size_px) else {
                        continue;
                    };
                    let mut glyphs = std::mem::take(&mut self.shaped_line);
                    self.text.shape_line(
                        text,
                        style.family.as_deref(),
                        style.size * scale,
                        style.weight,
                        style.italic,
                        &mut glyphs,
                    );
                    let col = self.to_gpu_color(Color {
                        a: 1.0,
                        ..style.color
                    });
                    let base_x = (pos.x * scale).round() as i32;
                    let base_y = (pos.y * scale).round() as i32;
                    let mut grew = false;
                    for g in &glyphs {
                        match self.emit_glyph(sc, g.cache_key, base_x + g.x, base_y + g.y, col) {
                            EmitStatus::Ok => {}
                            EmitStatus::Full => needs_redraw = true,
                            EmitStatus::Grew => {
                                grew = true;
                                break;
                            }
                        }
                    }
                    self.shaped_line = glyphs;
                    if grew {
                        return BatchOutcome {
                            grew: true,
                            needs_redraw: false,
                        };
                    }
                }
                Prim::Grid(grid) => {
                    let Some(sc) = self.current_scissor(size_px) else {
                        continue;
                    };
                    let outcome = self.build_grid(sc, grid, scale);
                    if outcome.grew {
                        return outcome;
                    }
                    needs_redraw |= outcome.needs_redraw;
                }
                Prim::Image {
                    rect,
                    image,
                    opacity,
                } => {
                    let Some(sc) = self.current_scissor(size_px) else {
                        continue;
                    };
                    if *opacity <= 0.0 || image.width == 0 || image.height == 0 {
                        continue;
                    }
                    self.ensure_image(image);
                    let idx = self.images.len() as u32;
                    self.images.push(ImageInstance {
                        rect: [
                            rect.x * scale,
                            rect.y * scale,
                            rect.w * scale,
                            rect.h * scale,
                        ],
                        opacity: *opacity,
                    });
                    self.batches.push(Batch::Image(sc, image.id, idx));
                }
            }
        }
        BatchOutcome {
            grew: false,
            needs_redraw,
        }
    }

    fn build_grid(&mut self, sc: Scissor, grid: &term_core::CellGrid, scale: f32) -> BatchOutcome {
        let mut needs_redraw = false;
        let cell_w = grid.cell.w * scale;
        let cell_h = grid.cell.h * scale;
        let ox = grid.origin.x * scale;
        let oy = grid.origin.y * scale;
        let cols = grid.cols as usize;
        let rows = grid.rows as usize;
        if cols == 0 || rows == 0 || cell_w <= 0.0 || cell_h <= 0.0 {
            return BatchOutcome {
                grew: false,
                needs_redraw: false,
            };
        }

        for r in 0..rows {
            let y = oy + r as f32 * cell_h;
            let mut c = 0;
            while c < cols {
                let Some(cell) = grid.cells.get(r * cols + c) else {
                    break;
                };
                if cell.attrs.contains(CellAttrs::WIDE_SPACER) || cell.bg.a <= 0.0 {
                    c += 1;
                    continue;
                }
                let bg = cell.bg;
                let start = c;
                let mut span_cols = if cell.attrs.contains(CellAttrs::WIDE) {
                    2
                } else {
                    1
                };
                c += span_cols;
                while c < cols {
                    let Some(next) = grid.cells.get(r * cols + c) else {
                        break;
                    };
                    if next.attrs.contains(CellAttrs::WIDE_SPACER) || next.bg != bg {
                        break;
                    }
                    let step = if next.attrs.contains(CellAttrs::WIDE) {
                        2
                    } else {
                        1
                    };
                    span_cols += step;
                    c += step;
                }
                let x = ox + start as f32 * cell_w;
                let w = span_cols as f32 * cell_w;
                self.push_rect_solid(sc, x, y, w, cell_h, bg);
            }
        }

        let font_size_px = self.fonts.size * scale;
        let line_h_px = cell_h;
        let family = self.fonts.family.clone();
        let mut cluster = String::new();

        for r in 0..rows {
            let y = oy + r as f32 * cell_h;
            for c in 0..cols {
                let Some(cell) = grid.cells.get(r * cols + c) else {
                    break;
                };
                if cell.attrs.contains(CellAttrs::WIDE_SPACER) {
                    continue;
                }
                if cell.ch == ' ' && cell.extra.is_empty() {
                    continue;
                }
                let x = ox + c as f32 * cell_w;
                let bold = cell.attrs.contains(CellAttrs::BOLD);
                let italic = cell.attrs.contains(CellAttrs::ITALIC);
                let shaped = if cell.extra.is_empty() {
                    self.text.shape_cell_char(
                        cell.ch,
                        &family,
                        font_size_px,
                        line_h_px,
                        bold,
                        italic,
                    )
                } else {
                    cluster.clear();
                    cluster.push(cell.ch);
                    cluster.push_str(&cell.extra);
                    self.text.shape_cluster(
                        &cluster,
                        &family,
                        font_size_px,
                        line_h_px,
                        bold,
                        italic,
                    )
                };
                if let Some(s) = shaped {
                    let fg = if cell.attrs.contains(CellAttrs::DIM) {
                        Color { a: 0.65, ..cell.fg }
                    } else {
                        Color { a: 1.0, ..cell.fg }
                    };
                    let col = self.to_gpu_color(fg);
                    let gx = x.round() as i32 + s.x;
                    let gy = (y + s.baseline).round() as i32 + s.y;
                    match self.emit_glyph(sc, s.cache_key, gx, gy, col) {
                        EmitStatus::Ok => {}
                        EmitStatus::Full => needs_redraw = true,
                        EmitStatus::Grew => {
                            return BatchOutcome {
                                grew: true,
                                needs_redraw: false,
                            };
                        }
                    }
                }
            }
        }

        let line_thick = scale.max(1.0);
        for r in 0..rows {
            let y = oy + r as f32 * cell_h;
            for c in 0..cols {
                let Some(cell) = grid.cells.get(r * cols + c) else {
                    break;
                };
                if cell.attrs.contains(CellAttrs::WIDE_SPACER) {
                    continue;
                }
                let span = if cell.attrs.contains(CellAttrs::WIDE) {
                    2.0
                } else {
                    1.0
                };
                let x = ox + c as f32 * cell_w;
                let w = cell_w * span;
                if cell.attrs.contains(CellAttrs::UNDERLINE) {
                    self.push_rect_solid(
                        sc,
                        x,
                        y + cell_h - line_thick * 1.5,
                        w,
                        line_thick,
                        cell.fg,
                    );
                }
                if cell.attrs.contains(CellAttrs::STRIKE) {
                    self.push_rect_solid(sc, x, y + cell_h * 0.5, w, line_thick, cell.fg);
                }
            }
        }
        BatchOutcome {
            grew: false,
            needs_redraw,
        }
    }

    fn push_rect_solid(&mut self, sc: Scissor, x: f32, y: f32, w: f32, h: f32, color: Color) {
        self.push_shape(
            sc,
            ShapeInstance {
                pos: [x, y],
                size: [w, h],
                p0: [x + w * 0.5, y + h * 0.5],
                p1: [w * 0.5, h * 0.5],
                fill: self.to_gpu_color(color),
                border_color: [0.0; 4],
                params: [0.0, 0.0, 0.0, 0.0],
            },
        );
    }

    fn emit_glyph(
        &mut self,
        sc: Scissor,
        cache_key: CacheKey,
        baseline_x: i32,
        baseline_y: i32,
        color: [f32; 4],
    ) -> EmitStatus {
        let entry = match self.atlas.get(&cache_key) {
            Some(e) => e,
            None => {
                let Some(bmp) = self.text.rasterize(cache_key) else {
                    return EmitStatus::Ok;
                };
                match self
                    .atlas
                    .insert(&self.device, &self.queue, &self.tex_bgl, cache_key, &bmp)
                {
                    InsertResult::Ok(e) => e,
                    InsertResult::Grew => return EmitStatus::Grew,
                    InsertResult::Full => return EmitStatus::Full,
                    InsertResult::Oversized => return EmitStatus::Ok,
                }
            }
        };
        if entry.width == 0 || entry.height == 0 {
            return EmitStatus::Ok;
        }
        let gx = (baseline_x + entry.left) as f32;
        let gy = (baseline_y - entry.top) as f32;
        self.push_glyph(
            sc,
            GlyphInstance {
                rect: [gx, gy, entry.width as f32, entry.height as f32],
                uv: entry.uv,
                color,
                is_color: if entry.is_color { 1.0 } else { 0.0 },
            },
        );
        EmitStatus::Ok
    }

    fn push_shape(&mut self, sc: Scissor, inst: ShapeInstance) {
        let idx = self.shapes.len() as u32;
        self.shapes.push(inst);
        if let Some(Batch::Shapes(b_sc, range)) = self.batches.last_mut()
            && *b_sc == sc
            && range.end == idx
        {
            range.end = idx + 1;
            return;
        }
        self.batches.push(Batch::Shapes(sc, idx..(idx + 1)));
    }

    fn push_glyph(&mut self, sc: Scissor, inst: GlyphInstance) {
        let idx = self.glyphs.len() as u32;
        self.glyphs.push(inst);
        if let Some(Batch::Glyphs(b_sc, range)) = self.batches.last_mut()
            && *b_sc == sc
            && range.end == idx
        {
            range.end = idx + 1;
            return;
        }
        self.batches.push(Batch::Glyphs(sc, idx..(idx + 1)));
    }

    fn ensure_image(&mut self, image: &Image) {
        if let Some(cached) = self.image_cache.get_mut(&image.id) {
            cached.last_frame = self.frame;
            return;
        }
        let format = if self.surface_srgb {
            wgpu::TextureFormat::Rgba8UnormSrgb
        } else {
            wgpu::TextureFormat::Rgba8Unorm
        };
        let texture = self.device.create_texture_with_data(
            &self.queue,
            &wgpu::TextureDescriptor {
                label: Some("scene_image"),
                size: wgpu::Extent3d {
                    width: image.width,
                    height: image.height,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage: wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            },
            wgpu::util::TextureDataOrder::LayerMajor,
            &image.rgba,
        );
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let bind_group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("scene_image_bg"),
            layout: &self.tex_bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&self.image_sampler),
                },
            ],
        });
        self.image_cache.insert(
            image.id,
            CachedImage {
                bind_group,
                last_frame: self.frame,
            },
        );
    }

    fn to_gpu_color(&self, c: Color) -> [f32; 4] {
        if self.surface_srgb {
            [
                srgb_to_linear(c.r),
                srgb_to_linear(c.g),
                srgb_to_linear(c.b),
                c.a,
            ]
        } else {
            [c.r, c.g, c.b, c.a]
        }
    }
}

fn srgb_to_linear(c: f32) -> f32 {
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

fn create_instance_buffer(device: &wgpu::Device, label: &str, size: usize) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some(label),
        size: size.max(64) as u64,
        usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

fn ensure_capacity(
    device: &wgpu::Device,
    buf: &mut wgpu::Buffer,
    cap: &mut usize,
    needed: usize,
    stride: usize,
    label: &str,
) {
    if needed <= *cap {
        return;
    }
    let next = needed.next_power_of_two();
    *buf = create_instance_buffer(device, label, next * stride);
    *cap = next;
}

#[allow(clippy::too_many_arguments)]
fn create_pipeline(
    device: &wgpu::Device,
    layout: &wgpu::PipelineLayout,
    shader: &wgpu::ShaderModule,
    vs: &str,
    fs: &str,
    stride: u64,
    attributes: &[wgpu::VertexAttribute],
    format: wgpu::TextureFormat,
) -> wgpu::RenderPipeline {
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(vs),
        layout: Some(layout),
        vertex: wgpu::VertexState {
            module: shader,
            entry_point: Some(vs),
            compilation_options: Default::default(),
            buffers: &[wgpu::VertexBufferLayout {
                array_stride: stride,
                step_mode: wgpu::VertexStepMode::Instance,
                attributes,
            }],
        },
        fragment: Some(wgpu::FragmentState {
            module: shader,
            entry_point: Some(fs),
            compilation_options: Default::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format,
                blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        primitive: wgpu::PrimitiveState::default(),
        depth_stencil: None,
        multisample: wgpu::MultisampleState::default(),
        multiview: None,
        cache: None,
    })
}

fn create_tex_bgl(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("tex_bgl"),
        entries: &[
            wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: true },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 1,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                count: None,
            },
        ],
    })
}

pub fn render_to_rgba(
    renderer: &mut Renderer,
    scene: &Scene,
    size_px: (u32, u32),
    scale: f32,
) -> Result<Vec<u8>, String> {
    render_to_rgba_outcome(renderer, scene, size_px, scale).map(|(rgba, _)| rgba)
}

fn render_to_rgba_outcome(
    renderer: &mut Renderer,
    scene: &Scene,
    size_px: (u32, u32),
    scale: f32,
) -> Result<(Vec<u8>, RenderOutcome), String> {
    if size_px.0 == 0 || size_px.1 == 0 {
        return Ok((Vec::new(), RenderOutcome::default()));
    }
    let format = if renderer.surface_srgb {
        wgpu::TextureFormat::Rgba8UnormSrgb
    } else {
        wgpu::TextureFormat::Rgba8Unorm
    };
    let tex = renderer.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("offscreen_target"),
        size: wgpu::Extent3d {
            width: size_px.0,
            height: size_px.1,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let view = tex.create_view(&wgpu::TextureViewDescriptor::default());
    let outcome = renderer.render(scene, &view, size_px, scale);

    let bpp = 4u32;
    let unpadded = size_px.0 * bpp;
    let align = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
    let padded = unpadded.div_ceil(align) * align;
    let readback = renderer.device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("offscreen_readback"),
        size: (padded * size_px.1) as u64,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });

    let mut enc = renderer
        .device
        .create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("readback_encoder"),
        });
    enc.copy_texture_to_buffer(
        wgpu::TexelCopyTextureInfo {
            texture: &tex,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        wgpu::TexelCopyBufferInfo {
            buffer: &readback,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(padded),
                rows_per_image: Some(size_px.1),
            },
        },
        wgpu::Extent3d {
            width: size_px.0,
            height: size_px.1,
            depth_or_array_layers: 1,
        },
    );
    renderer.queue.submit(std::iter::once(enc.finish()));

    let slice = readback.slice(..);
    let (tx, rx) = std::sync::mpsc::channel();
    slice.map_async(wgpu::MapMode::Read, move |res| {
        let _ = tx.send(res);
    });
    let _ = renderer.device.poll(wgpu::PollType::Wait);
    rx.recv()
        .map_err(|e| format!("readback channel: {e}"))?
        .map_err(|e| format!("readback map: {e}"))?;

    let data = slice.get_mapped_range();
    let mut out = Vec::with_capacity((unpadded * size_px.1) as usize);
    for row in 0..size_px.1 as usize {
        let start = row * padded as usize;
        out.extend_from_slice(&data[start..start + unpadded as usize]);
    }
    drop(data);
    readback.unmap();
    Ok((out, outcome))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Mutex, MutexGuard, OnceLock};
    use term_core::{Cell, CellGrid, Point, TextStyle, Weight};

    fn test_fonts() -> Fonts {
        Fonts::new("Liberation Mono", 14.0, 1.2)
            .with_font_bytes(include_bytes!("../tests/fonts/LiberationMono-Regular.ttf").as_slice())
    }

    struct Gpu {
        device: wgpu::Device,
        queue: wgpu::Queue,
    }

    static GPU: OnceLock<Option<Gpu>> = OnceLock::new();
    static GPU_LOCK: Mutex<()> = Mutex::new(());

    fn init_gpu() -> Option<Gpu> {
        let instance = wgpu::Instance::default();
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            force_fallback_adapter: false,
            compatible_surface: None,
        }))
        .or_else(|_| {
            pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::LowPower,
                force_fallback_adapter: true,
                compatible_surface: None,
            }))
        })
        .ok();
        let Some(adapter) = adapter else {
            assert!(
                std::env::var("TERM_RENDER_SKIP_GPU").as_deref() == Ok("1"),
                "no wgpu adapter available (set TERM_RENDER_SKIP_GPU=1 to skip)"
            );
            return None;
        };
        let (device, queue) =
            pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default())).ok()?;
        Some(Gpu { device, queue })
    }

    fn require_gpu_unit() -> Option<(MutexGuard<'static, ()>, &'static Gpu)> {
        let guard = GPU_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let gpu = GPU.get_or_init(init_gpu).as_ref()?;
        Some((guard, gpu))
    }

    #[test]
    fn small_atlas_overflow_matches_large_atlas() {
        let Some((_guard, gpu)) = require_gpu_unit() else {
            return;
        };
        let (device, queue) = (&gpu.device, &gpu.queue);
        let format = wgpu::TextureFormat::Rgba8UnormSrgb;
        let mut small = Renderer::with_atlas_sizes(device, queue, format, test_fonts(), 64, 4096);
        let mut large = Renderer::new(device, queue, format, test_fonts());
        let cell = large.cell_size();

        let mut cells = Vec::new();
        for ch in '!'..='z' {
            cells.push(Cell {
                ch,
                extra: "".into(),
                fg: Color::rgb8(230, 230, 235),
                bg: Color::rgb8(20, 22, 26),
                attrs: CellAttrs::default(),
            });
        }
        let cols = 15u16;
        let rows = (cells.len() as u16).div_ceil(cols);
        while cells.len() < cols as usize * rows as usize {
            cells.push(Cell {
                ch: ' ',
                extra: "".into(),
                fg: Color::rgb8(230, 230, 235),
                bg: Color::rgb8(20, 22, 26),
                attrs: CellAttrs::default(),
            });
        }

        let mut scene = Scene::default();
        scene.push(Prim::Grid(CellGrid {
            origin: Point::new(8.0, 8.0),
            cell,
            cols,
            rows,
            cells,
        }));
        scene.text(
            Point::new(8.0, 140.0),
            "Overflow Re-Emit 0123456789",
            TextStyle {
                family: Some("Liberation Mono".into()),
                size: 20.0,
                weight: Weight::Regular,
                italic: false,
                color: Color::rgb8(245, 169, 127),
            },
        );

        let rgba_small = render_to_rgba(&mut small, &scene, (320, 200), 1.0).unwrap();
        let rgba_large = render_to_rgba(&mut large, &scene, (320, 200), 1.0).unwrap();
        assert_eq!(rgba_small, rgba_large);
    }

    #[test]
    fn oversized_glyph_is_skipped_without_panic() {
        let Some((_guard, gpu)) = require_gpu_unit() else {
            return;
        };
        let (device, queue) = (&gpu.device, &gpu.queue);
        let format = wgpu::TextureFormat::Rgba8UnormSrgb;
        let mut tiny = Renderer::with_atlas_sizes(device, queue, format, test_fonts(), 16, 16);

        let mut scene = Scene::default();
        scene.rect(Rect::new(0.0, 0.0, 100.0, 80.0), Color::rgb8(13, 13, 15));
        scene.text(
            Point::new(4.0, 4.0),
            "W",
            TextStyle {
                family: Some("Liberation Mono".into()),
                size: 48.0,
                weight: Weight::Regular,
                italic: false,
                color: Color::rgb8(255, 255, 255),
            },
        );

        let (rgba, outcome) = render_to_rgba_outcome(&mut tiny, &scene, (100, 80), 1.0).unwrap();
        assert!(!outcome.needs_redraw);
        assert_eq!(rgba.len(), 100 * 80 * 4);
        let bg_px = &rgba[(70 * 100 + 80) * 4..(70 * 100 + 80) * 4 + 4];
        assert_eq!(bg_px, [13, 13, 15, 255]);
    }

    #[test]
    fn max_size_atlas_resets_and_requests_redraw() {
        let Some((_guard, gpu)) = require_gpu_unit() else {
            return;
        };
        let (device, queue) = (&gpu.device, &gpu.queue);
        let format = wgpu::TextureFormat::Rgba8UnormSrgb;
        let mut capped = Renderer::with_atlas_sizes(device, queue, format, test_fonts(), 64, 64);
        let mut large = Renderer::new(device, queue, format, test_fonts());

        let mut scene1 = Scene::default();
        scene1.rect(Rect::new(0.0, 0.0, 260.0, 60.0), Color::rgb8(13, 13, 15));
        scene1.text(
            Point::new(8.0, 12.0),
            "ABCDEFGHIJKLMNOPQRSTUVWXYZ",
            TextStyle {
                family: Some("Liberation Mono".into()),
                size: 14.0,
                weight: Weight::Regular,
                italic: false,
                color: Color::rgb8(230, 230, 235),
            },
        );
        let (_, first_outcome) =
            render_to_rgba_outcome(&mut capped, &scene1, (260, 60), 1.0).unwrap();
        assert!(!first_outcome.needs_redraw);

        let mut scene2 = Scene::default();
        scene2.rect(Rect::new(0.0, 0.0, 260.0, 60.0), Color::rgb8(13, 13, 15));
        scene2.text(
            Point::new(8.0, 12.0),
            "abcdefghijklmnopqrstuvwxyz",
            TextStyle {
                family: Some("Liberation Mono".into()),
                size: 14.0,
                weight: Weight::Regular,
                italic: false,
                color: Color::rgb8(230, 230, 235),
            },
        );
        let (_, overflow_outcome) =
            render_to_rgba_outcome(&mut capped, &scene2, (260, 60), 1.0).unwrap();
        assert!(overflow_outcome.needs_redraw);

        let (rgba_capped, second_outcome) =
            render_to_rgba_outcome(&mut capped, &scene2, (260, 60), 1.0).unwrap();
        assert!(!second_outcome.needs_redraw);
        let rgba_large = render_to_rgba(&mut large, &scene2, (260, 60), 1.0).unwrap();
        assert_eq!(rgba_capped, rgba_large);
    }
}
