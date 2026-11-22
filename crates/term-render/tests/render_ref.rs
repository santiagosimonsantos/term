use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};

use term_core::{
    Border, Cell, CellAttrs, CellGrid, Color, Image, Point, Prim, Rect, Scene, TextStyle, Weight,
};
use term_render::{Fonts, Renderer, cell_size, render_to_rgba};

fn test_fonts() -> Fonts {
    Fonts::new("Liberation Mono", 14.0, 1.2)
        .with_font_bytes(include_bytes!("fonts/LiberationMono-Regular.ttf").as_slice())
        .with_font_bytes(include_bytes!("fonts/LiberationMono-Bold.ttf").as_slice())
        .with_font_bytes(include_bytes!("fonts/LiberationMono-Italic.ttf").as_slice())
}

struct Gpu {
    device: wgpu::Device,
    queue: wgpu::Queue,
    name: String,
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
        eprintln!("SKIP: no wgpu adapter available (TERM_RENDER_SKIP_GPU=1)");
        return None;
    };
    let info = adapter.get_info();
    let (device, queue) =
        pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default())).ok()?;
    Some(Gpu {
        device,
        queue,
        name: format!("{} ({:?})", info.name, info.backend),
    })
}

fn require_gpu() -> Option<(MutexGuard<'static, ()>, &'static Gpu)> {
    let guard = GPU_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let gpu = GPU.get_or_init(init_gpu).as_ref()?;
    Some((guard, gpu))
}

fn c(hex: &str) -> Color {
    Color::from_hex(hex).unwrap()
}

fn build_test_scene(cell: term_core::Size) -> Scene {
    let mut scene = Scene::default();

    scene.push(Prim::Rect {
        rect: Rect::new(0.0, 0.0, 480.0, 320.0),
        fill: c("#0d0d0fd9"),
        radius: 12.0,
        border: Some(Border {
            width: 2.0,
            color: c("#f5a97f"),
        }),
    });

    scene.push(Prim::Line {
        from: Point::new(16.0, 48.0),
        to: Point::new(464.0, 48.0),
        width: 2.0,
        color: c("#26262b"),
    });
    scene.push(Prim::Line {
        from: Point::new(360.0, 12.0),
        to: Point::new(460.0, 42.0),
        width: 2.5,
        color: c("#61afef"),
    });

    scene.text(
        Point::new(16.0, 14.0),
        "Term Render Title",
        TextStyle {
            family: Some("Liberation Mono".into()),
            size: 22.0,
            weight: Weight::Bold,
            italic: false,
            color: c("#f5a97f"),
        },
    );
    scene.text(
        Point::new(260.0, 22.0),
        "sub 12px",
        TextStyle {
            family: Some("Liberation Mono".into()),
            size: 12.0,
            weight: Weight::Regular,
            italic: true,
            color: c("#98c379"),
        },
    );

    scene.clipped(Rect::new(16.0, 60.0, 220.0, 120.0), |s| {
        s.push(Prim::Rect {
            rect: Rect::new(16.0, 60.0, 260.0, 140.0),
            fill: c("#1c1c21"),
            radius: 8.0,
            border: Some(Border {
                width: 1.5,
                color: c("#61afef"),
            }),
        });
        s.clipped(Rect::new(24.0, 68.0, 102.0, 32.0), |s| {
            let mut cells = Vec::new();
            let text_row1: &[(char, CellAttrs, &str)] = &[
                ('B', CellAttrs::BOLD, "#e06c75"),
                ('o', CellAttrs::BOLD, "#e06c75"),
                ('l', CellAttrs::BOLD, "#e06c75"),
                ('d', CellAttrs::BOLD, "#e06c75"),
                (' ', CellAttrs::default(), "#d6d6d6"),
                ('I', CellAttrs::ITALIC, "#e5c07b"),
                ('t', CellAttrs::ITALIC, "#e5c07b"),
                ('a', CellAttrs::ITALIC, "#e5c07b"),
                ('l', CellAttrs::ITALIC, "#e5c07b"),
                (' ', CellAttrs::default(), "#d6d6d6"),
                ('W', CellAttrs::WIDE, "#56b6c2"),
                (' ', CellAttrs::WIDE_SPACER, "#56b6c2"),
                ('!', CellAttrs::UNDERLINE, "#98c379"),
                ('X', CellAttrs::STRIKE, "#c678dd"),
            ];
            for &(ch, attrs, hex) in text_row1 {
                cells.push(Cell {
                    ch,
                    extra: "".into(),
                    fg: c(hex),
                    bg: c("#111114"),
                    attrs,
                });
            }
            for i in 0..14 {
                let ch = (b'0' + (i % 10)) as char;
                cells.push(Cell {
                    ch,
                    extra: "".into(),
                    fg: c("#d6d6d6"),
                    bg: if i % 2 == 0 {
                        Color::TRANSPARENT
                    } else {
                        c("#2a2f3a")
                    },
                    attrs: if i < 4 {
                        CellAttrs::DIM
                    } else {
                        CellAttrs::default()
                    },
                });
            }
            s.push(Prim::Grid(CellGrid {
                origin: Point::new(28.0, 74.0),
                cell,
                cols: 14,
                rows: 2,
                cells,
            }));
        });
        s.clipped(Rect::new(24.0, 118.0, 170.0, 38.0), |s| {
            let mut full_cells = Vec::new();
            let row: &[(char, CellAttrs, &str)] = &[
                ('W', CellAttrs::WIDE, "#56b6c2"),
                (' ', CellAttrs::WIDE_SPACER, "#56b6c2"),
                ('!', CellAttrs::UNDERLINE, "#98c379"),
                ('X', CellAttrs::STRIKE, "#c678dd"),
                (' ', CellAttrs::default(), "#d6d6d6"),
                ('D', CellAttrs::DIM, "#d6d6d6"),
                ('i', CellAttrs::DIM, "#d6d6d6"),
                ('m', CellAttrs::DIM, "#d6d6d6"),
            ];
            for &(ch, attrs, hex) in row {
                full_cells.push(Cell {
                    ch,
                    extra: "".into(),
                    fg: c(hex),
                    bg: c("#111114"),
                    attrs,
                });
            }
            s.push(Prim::Grid(CellGrid {
                origin: Point::new(28.0, 122.0),
                cell,
                cols: 8,
                rows: 1,
                cells: full_cells,
            }));
        });
        s.clipped(Rect::new(500.0, 500.0, 20.0, 20.0), |s| {
            s.rect(Rect::new(0.0, 0.0, 480.0, 320.0), c("#ff0000"));
        });
    });

    scene.clipped(Rect::new(260.0, 195.0, 115.0, 20.0), |s| {
        s.rect(Rect::new(260.0, 195.0, 115.0, 20.0), c("#1c1c21"));
        s.text(
            Point::new(264.0, 196.0),
            "Clipped Free Text",
            TextStyle {
                family: Some("Liberation Mono".into()),
                size: 16.0,
                weight: Weight::Bold,
                italic: false,
                color: c("#e5c07b"),
            },
        );
    });

    let mut rgba = Vec::with_capacity(16 * 16 * 4);
    for y in 0..16u8 {
        for x in 0..16u8 {
            let dark = ((x / 4) + (y / 4)) % 2 == 0;
            if dark {
                rgba.extend_from_slice(&[97, 175, 239, 255]);
            } else {
                rgba.extend_from_slice(&[245, 169, 127, 255]);
            }
        }
    }
    let img = Image::new(16, 16, Arc::from(rgba)).unwrap();
    scene.push(Prim::Image {
        rect: Rect::new(260.0, 70.0, 96.0, 96.0),
        image: img,
        opacity: 0.9,
    });

    scene
}

fn load_png(path: &Path) -> (u32, u32, Vec<u8>) {
    let file = std::fs::File::open(path).unwrap();
    let decoder = png::Decoder::new(file);
    let mut reader = decoder.read_info().unwrap();
    let mut buf = vec![0; reader.output_buffer_size()];
    let info = reader.next_frame(&mut buf).unwrap();
    buf.truncate(info.buffer_size());
    (info.width, info.height, buf)
}

fn save_png(path: &Path, w: u32, h: u32, rgba: &[u8]) {
    if let Some(p) = path.parent() {
        std::fs::create_dir_all(p).unwrap();
    }
    let file = std::fs::File::create(path).unwrap();
    let mut encoder = png::Encoder::new(file, w, h);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().unwrap();
    writer.write_image_data(rgba).unwrap();
}

#[test]
fn cell_size_is_positive_and_scales() {
    let f1 = test_fonts();
    let f2 = Fonts {
        size: 28.0,
        ..test_fonts()
    };
    let s1 = cell_size(&f1);
    let s2 = cell_size(&f2);
    assert!(s1.w > 0.0 && s1.h > 0.0);
    assert!(s2.w > s1.w * 1.5 && s2.h > s1.h * 1.5);
}

#[test]
fn offscreen_scene_matches_reference_image() {
    let Some((_guard, gpu)) = require_gpu() else {
        return;
    };
    eprintln!("adapter: {}", gpu.name);
    let (device, queue) = (&gpu.device, &gpu.queue);

    let fonts = test_fonts();
    let mut renderer = Renderer::new(device, queue, wgpu::TextureFormat::Rgba8UnormSrgb, fonts);
    let cell = renderer.cell_size();
    let scene = build_test_scene(cell);
    let rgba = render_to_rgba(&mut renderer, &scene, (480, 320), 1.0).unwrap();

    let ref_path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/ref/scene.png");
    if std::env::var_os("UPDATE_REF").is_some() {
        save_png(&ref_path, 480, 320, &rgba);
    }
    let (rw, rh, expected) = load_png(&ref_path);
    assert_eq!((rw, rh), (480, 320));
    assert_eq!(rgba.len(), expected.len());

    let mut mismatched = 0usize;
    let mut max_diff = 0u8;
    for (a, b) in rgba
        .as_chunks::<4>()
        .0
        .iter()
        .zip(expected.as_chunks::<4>().0.iter())
    {
        let diff = (0..4).map(|i| a[i].abs_diff(b[i])).max().unwrap_or(0);
        max_diff = max_diff.max(diff);
        if diff > 8 {
            mismatched += 1;
        }
    }
    let total_px = 480 * 320;
    assert!(
        mismatched * 200 <= total_px,
        "reference mismatch: {mismatched}/{total_px} pixels differed > 8 (max_diff={max_diff})"
    );
}

#[test]
fn opaque_text_over_translucent_background_and_image_cache() {
    let Some((_guard, gpu)) = require_gpu() else {
        return;
    };
    let (device, queue) = (&gpu.device, &gpu.queue);
    let mut renderer = Renderer::new(
        device,
        queue,
        wgpu::TextureFormat::Rgba8UnormSrgb,
        test_fonts(),
    );

    let mut scene = Scene::default();
    scene.rect(Rect::new(0.0, 0.0, 200.0, 80.0), c("#10203080"));
    scene.text(
        Point::new(10.0, 12.0),
        "MMMM",
        TextStyle {
            family: Some("Liberation Mono".into()),
            size: 32.0,
            weight: Weight::Bold,
            italic: false,
            color: c("#ffffff"),
        },
    );
    let img = Image::new(4, 4, Arc::from(vec![200u8; 4 * 4 * 4])).unwrap();
    scene.push(Prim::Image {
        rect: Rect::new(150.0, 10.0, 32.0, 32.0),
        image: img,
        opacity: 1.0,
    });

    let rgba = render_to_rgba(&mut renderer, &scene, (200, 80), 1.0).unwrap();
    assert_eq!(renderer.cached_images(), 1);
    let _ = render_to_rgba(&mut renderer, &scene, (200, 80), 1.0).unwrap();
    assert_eq!(renderer.cached_images(), 1);

    let bg_pixel_alpha = rgba[(75 * 200 + 190) * 4 + 3];
    assert!(
        bg_pixel_alpha > 110 && bg_pixel_alpha < 145,
        "expected translucent bg alpha ~128, got {bg_pixel_alpha}"
    );
    let rgba_ref = &rgba;
    let max_text_alpha = (10..48)
        .flat_map(|y| (10..120).map(move |x| rgba_ref[(y * 200 + x) * 4 + 3]))
        .max()
        .unwrap_or(0);
    assert_eq!(
        max_text_alpha, 255,
        "text over translucent bg must be opaque"
    );
}

#[test]
fn hidpi_scale_doubles_rendered_region() {
    let Some((_guard, gpu)) = require_gpu() else {
        return;
    };
    let (device, queue) = (&gpu.device, &gpu.queue);
    let mut renderer = Renderer::new(
        device,
        queue,
        wgpu::TextureFormat::Rgba8UnormSrgb,
        test_fonts(),
    );

    let mut scene = Scene::default();
    scene.rect(Rect::new(0.0, 0.0, 50.0, 40.0), c("#61afef"));
    scene.text(
        Point::new(4.0, 4.0),
        "Hi",
        TextStyle {
            family: Some("Liberation Mono".into()),
            size: 14.0,
            weight: Weight::Bold,
            italic: false,
            color: c("#ffffff"),
        },
    );

    let rgba = render_to_rgba(&mut renderer, &scene, (120, 100), 2.0).unwrap();
    let inside_a = rgba[(75 * 120 + 95) * 4 + 3];
    let outside_a = rgba[(85 * 120 + 105) * 4 + 3];
    assert_eq!(inside_a, 255);
    assert_eq!(outside_a, 0);
}

#[test]
fn monospace_grid_renders_contiguous_cells_even_with_missing_font_name() {
    let Some((_guard, gpu)) = require_gpu() else {
        return;
    };
    let fonts = Fonts::new("NoSuchFontFamilyXYZ", 14.0, 1.2)
        .with_font_bytes(include_bytes!("fonts/LiberationMono-Regular.ttf").as_slice());
    let mut fallback = Renderer::new(
        &gpu.device,
        &gpu.queue,
        wgpu::TextureFormat::Rgba8UnormSrgb,
        fonts,
    );
    let mut exact = Renderer::new(
        &gpu.device,
        &gpu.queue,
        wgpu::TextureFormat::Rgba8UnormSrgb,
        test_fonts(),
    );

    let cell = fallback.cell_size();
    assert_eq!(cell, exact.cell_size());

    let text = "MMMM|||| iiii";
    let cells: Vec<Cell> = text
        .chars()
        .map(|ch| Cell {
            ch,
            extra: "".into(),
            fg: c("#ffffff"),
            bg: c("#0d0d0f"),
            attrs: CellAttrs::default(),
        })
        .collect();
    let mut scene = Scene::default();
    scene.push(Prim::Grid(CellGrid {
        origin: Point::new(8.0, 8.0),
        cell,
        cols: cells.len() as u16,
        rows: 1,
        cells,
    }));

    let rgba_fallback = render_to_rgba(&mut fallback, &scene, (160, 40), 1.0).unwrap();
    let rgba_exact = render_to_rgba(&mut exact, &scene, (160, 40), 1.0).unwrap();
    assert_eq!(rgba_fallback, rgba_exact);
}
