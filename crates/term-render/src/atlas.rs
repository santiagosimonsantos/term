use std::collections::HashMap;

use cosmic_text::CacheKey;

pub(crate) struct GlyphBitmap<'a> {
    pub left: i32,
    pub top: i32,
    pub width: u32,
    pub height: u32,
    pub is_color: bool,
    pub rgba: &'a [u8],
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct AtlasEntry {
    pub uv: [f32; 4],
    pub left: i32,
    pub top: i32,
    pub width: u32,
    pub height: u32,
    pub is_color: bool,
}

pub(crate) struct GlyphAtlas {
    texture: wgpu::Texture,
    view: wgpu::TextureView,
    sampler: wgpu::Sampler,
    bind_group: wgpu::BindGroup,
    format: wgpu::TextureFormat,
    size: u32,
    cursor_x: u32,
    cursor_y: u32,
    row_h: u32,
    entries: HashMap<CacheKey, AtlasEntry>,
}

impl GlyphAtlas {
    pub fn new(device: &wgpu::Device, layout: &wgpu::BindGroupLayout, surface_srgb: bool) -> Self {
        let size = 1024;
        let format = if surface_srgb {
            wgpu::TextureFormat::Rgba8UnormSrgb
        } else {
            wgpu::TextureFormat::Rgba8Unorm
        };
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("glyph_sampler"),
            mag_filter: wgpu::FilterMode::Nearest,
            min_filter: wgpu::FilterMode::Nearest,
            ..Default::default()
        });
        let (texture, view, bind_group) =
            create_atlas_texture(device, layout, &sampler, format, size);
        Self {
            texture,
            view,
            sampler,
            bind_group,
            format,
            size,
            cursor_x: 1,
            cursor_y: 1,
            row_h: 0,
            entries: HashMap::new(),
        }
    }

    pub fn bind_group(&self) -> &wgpu::BindGroup {
        &self.bind_group
    }

    pub fn get(&self, key: &CacheKey) -> Option<AtlasEntry> {
        self.entries.get(key).copied()
    }

    pub fn insert(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        layout: &wgpu::BindGroupLayout,
        key: CacheKey,
        bmp: &GlyphBitmap<'_>,
    ) -> AtlasEntry {
        if bmp.width == 0 || bmp.height == 0 {
            let entry = AtlasEntry {
                uv: [0.0; 4],
                left: bmp.left,
                top: bmp.top,
                width: 0,
                height: 0,
                is_color: bmp.is_color,
            };
            self.entries.insert(key, entry);
            return entry;
        }

        let Some((x, y)) = self.alloc(bmp.width, bmp.height) else {
            self.grow_or_reset(device, layout);
            let (x, y) = self
                .alloc(bmp.width, bmp.height)
                .expect("glyph fits in atlas");
            return self.write_entry(queue, key, x, y, bmp);
        };

        self.write_entry(queue, key, x, y, bmp)
    }

    fn alloc(&mut self, w: u32, h: u32) -> Option<(u32, u32)> {
        let pad = 1;
        if self.cursor_x + w + pad > self.size {
            self.cursor_x = 1;
            self.cursor_y += self.row_h + pad;
            self.row_h = 0;
        }
        if self.cursor_y + h + pad > self.size {
            return None;
        }
        let pos = (self.cursor_x, self.cursor_y);
        self.cursor_x += w + pad;
        self.row_h = self.row_h.max(h);
        Some(pos)
    }

    fn grow_or_reset(&mut self, device: &wgpu::Device, layout: &wgpu::BindGroupLayout) {
        if self.size < 4096 {
            self.size *= 2;
        }
        let (texture, view, bind_group) =
            create_atlas_texture(device, layout, &self.sampler, self.format, self.size);
        self.texture = texture;
        self.view = view;
        self.bind_group = bind_group;
        self.cursor_x = 1;
        self.cursor_y = 1;
        self.row_h = 0;
        self.entries.clear();
    }

    fn write_entry(
        &mut self,
        queue: &wgpu::Queue,
        key: CacheKey,
        x: u32,
        y: u32,
        bmp: &GlyphBitmap<'_>,
    ) -> AtlasEntry {
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &self.texture,
                mip_level: 0,
                origin: wgpu::Origin3d { x, y, z: 0 },
                aspect: wgpu::TextureAspect::All,
            },
            bmp.rgba,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(bmp.width * 4),
                rows_per_image: Some(bmp.height),
            },
            wgpu::Extent3d {
                width: bmp.width,
                height: bmp.height,
                depth_or_array_layers: 1,
            },
        );
        let s = self.size as f32;
        let entry = AtlasEntry {
            uv: [
                x as f32 / s,
                y as f32 / s,
                (x + bmp.width) as f32 / s,
                (y + bmp.height) as f32 / s,
            ],
            left: bmp.left,
            top: bmp.top,
            width: bmp.width,
            height: bmp.height,
            is_color: bmp.is_color,
        };
        self.entries.insert(key, entry);
        entry
    }
}

fn create_atlas_texture(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    sampler: &wgpu::Sampler,
    format: wgpu::TextureFormat,
    size: u32,
) -> (wgpu::Texture, wgpu::TextureView, wgpu::BindGroup) {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("glyph_atlas"),
        size: wgpu::Extent3d {
            width: size,
            height: size,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
    let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("glyph_atlas_bg"),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(&view),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::Sampler(sampler),
            },
        ],
    });
    (texture, view, bind_group)
}
