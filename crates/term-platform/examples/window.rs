use std::time::{Duration, Instant};

use term_core::{Border, Color, Event, Key, NamedKey, Point, Prim, Rect, Scene, TextStyle, Weight};
use term_platform::{Decorations, PlatformApp, WindowContext, WindowOptions, run};
use term_render::{Fonts, Renderer};

struct Demo {
    opacity: f32,
    renderer: Option<Renderer>,
    typed: String,
    deadline: Option<Instant>,
}

impl PlatformApp for Demo {
    fn init(&mut self, ctx: &mut WindowContext<'_>) {
        self.renderer = Some(Renderer::new(
            &ctx.gpu.device,
            &ctx.gpu.queue,
            ctx.gpu.format(),
            Fonts::default(),
        ));
        if let Some(d) = self.deadline {
            let waker = ctx.waker.clone();
            std::thread::spawn(move || {
                let now = Instant::now();
                if d > now {
                    std::thread::sleep(d - now);
                }
                waker.wake();
            });
        }
    }

    fn on_wake(&mut self, ctx: &mut WindowContext<'_>) {
        if self.deadline.is_some_and(|d| Instant::now() >= d) {
            ctx.exit();
        }
    }

    fn on_event(&mut self, ev: Event, ctx: &mut WindowContext<'_>) {
        match ev {
            Event::Key(ke) if ke.pressed && ke.key == Key::Named(NamedKey::Escape) => {
                ctx.exit();
            }
            Event::Key(ke) if ke.pressed && ke.key == Key::Named(NamedKey::Backspace) => {
                self.typed.pop();
                ctx.request_redraw();
            }
            Event::Text(t) => {
                self.typed.push_str(&t);
                ctx.request_redraw();
            }
            _ => {}
        }
    }

    fn on_redraw(&mut self, view: &wgpu::TextureView, size_px: (u32, u32), scale: f32) -> bool {
        let Some(renderer) = self.renderer.as_mut() else {
            return false;
        };
        let w = size_px.0 as f32 / scale.max(0.25);
        let h = size_px.1 as f32 / scale.max(0.25);

        let mut scene = Scene::default();
        scene.push(Prim::Rect {
            rect: Rect::new(0.0, 0.0, w, h),
            fill: Color::rgb8(13, 13, 15).with_alpha(self.opacity),
            radius: 12.0,
            border: Some(Border {
                width: 2.0,
                color: Color::rgb8(245, 169, 127),
            }),
        });
        scene.text(
            Point::new(24.0, 24.0),
            format!(
                "term-platform (opacity = {:.2}, scale = {:.2})",
                self.opacity, scale
            ),
            TextStyle {
                family: None,
                size: 20.0,
                weight: Weight::Bold,
                italic: false,
                color: Color::rgb8(245, 169, 127),
            },
        );
        scene.text(
            Point::new(24.0, 68.0),
            "Texto nitido sobre fondo con transparencia y desenfoque",
            TextStyle {
                family: None,
                size: 15.0,
                weight: Weight::Regular,
                italic: false,
                color: Color::rgb8(214, 214, 214),
            },
        );
        scene.text(
            Point::new(24.0, 112.0),
            format!("> {}_", self.typed),
            TextStyle {
                family: None,
                size: 16.0,
                weight: Weight::Medium,
                italic: false,
                color: Color::rgb8(152, 195, 121),
            },
        );

        renderer.render(&scene, view, size_px, scale).needs_redraw
    }
}

fn main() {
    let mut opacity = 0.85f32;
    let mut title = String::from("term-platform-demo");
    let mut exit_ms: Option<u64> = None;

    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--opacity" => {
                if let Some(v) = args.next() {
                    opacity = v.parse().unwrap_or(opacity);
                }
            }
            "--title" => {
                if let Some(v) = args.next() {
                    title = v;
                }
            }
            "--exit-ms" => {
                if let Some(v) = args.next() {
                    exit_ms = v.parse().ok();
                }
            }
            _ => {}
        }
    }

    let opts = WindowOptions {
        title,
        width: 600.0,
        height: 180.0,
        opacity,
        blur: true,
        decorations: Decorations::Minimal,
    };
    let app = Demo {
        opacity,
        renderer: None,
        typed: String::from("hola IME"),
        deadline: exit_ms.map(|ms| Instant::now() + Duration::from_millis(ms)),
    };
    run(opts, app).expect("window run");
}
