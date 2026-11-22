use std::time::Instant;

use term_core::{Cell, CellAttrs, CellGrid, Color, Point, Prim, Rect, Scene, TextStyle, Weight};
use term_render::{Fonts, Renderer};

fn main() {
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
    .expect("no wgpu adapter");

    let info = adapter.get_info();
    let (device, queue) =
        pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default()))
            .expect("request_device");

    let format = wgpu::TextureFormat::Rgba8UnormSrgb;
    let fonts = Fonts::new("Liberation Mono", 14.0, 1.2)
        .with_font_bytes(include_bytes!("../tests/fonts/LiberationMono-Regular.ttf").as_slice());
    let mut renderer = Renderer::new(&device, &queue, format, fonts);
    let cell = renderer.cell_size();

    let cols = 80u16;
    let rows = 24u16;
    let mut cells = Vec::with_capacity(cols as usize * rows as usize);
    let bg = Color::rgb8(13, 13, 15);
    let fg = Color::rgb8(214, 214, 214);
    for r in 0..rows {
        for c in 0..cols {
            let ch = char::from(b'a' + ((r + c) % 26) as u8);
            cells.push(Cell {
                ch,
                extra: "".into(),
                fg,
                bg,
                attrs: CellAttrs::default(),
            });
        }
    }

    let mut scene = Scene::default();
    scene.rect(Rect::new(0.0, 0.0, 1200.0, 720.0), bg);
    scene.rect(Rect::new(0.0, 0.0, 220.0, 720.0), Color::rgb8(17, 17, 20));
    scene.text(
        Point::new(16.0, 16.0),
        "Workspace - main",
        TextStyle {
            family: Some("Liberation Mono".into()),
            size: 14.0,
            weight: Weight::Regular,
            italic: false,
            color: fg,
        },
    );
    scene.push(Prim::Grid(CellGrid {
        origin: Point::new(228.0, 12.0),
        cell,
        cols,
        rows,
        cells,
    }));

    let tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("bench_target"),
        size: wgpu::Extent3d {
            width: 1200,
            height: 720,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
    });
    let view = tex.create_view(&wgpu::TextureViewDescriptor::default());

    for _ in 0..5 {
        renderer.render(&scene, &view, (1200, 720), 1.0);
        let _ = device.poll(wgpu::PollType::Wait);
    }

    let mut times_ms = Vec::with_capacity(100);
    for _ in 0..100 {
        let t0 = Instant::now();
        renderer.render(&scene, &view, (1200, 720), 1.0);
        let _ = device.poll(wgpu::PollType::Wait);
        times_ms.push(t0.elapsed().as_secs_f64() * 1000.0);
    }
    times_ms.sort_by(f64::total_cmp);
    let avg = times_ms.iter().sum::<f64>() / times_ms.len() as f64;
    let p50 = times_ms[times_ms.len() / 2];
    let p95 = times_ms[(times_ms.len() * 95) / 100];
    println!(
        "adapter=\"{}\" backend={:?} frames=100 avg_ms={avg:.3} p50_ms={p50:.3} p95_ms={p95:.3}",
        info.name, info.backend
    );
}
