use std::sync::Arc;

use term_core::{Event, MouseEvent, MouseKind, Point, Size, Waker};
use winit::application::ApplicationHandler;
use winit::dpi::{LogicalPosition, LogicalSize, PhysicalSize};
use winit::event::{ElementState, MouseButton, WindowEvent};
use winit::event_loop::{ActiveEventLoop, EventLoop, EventLoopProxy};
use winit::keyboard::ModifiersState;
use winit::window::{Window, WindowAttributes, WindowId};

use crate::keys::{
    from_winit_key_event, translate_cursor, translate_ime, translate_mods, translate_mouse_input,
    translate_wheel,
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Decorations {
    Full,
    #[default]
    Minimal,
    None,
}

#[derive(Clone, Debug, PartialEq)]
pub struct WindowOptions {
    pub title: String,
    pub width: f32,
    pub height: f32,
    pub transparent: bool,
    pub blur: bool,
    pub decorations: Decorations,
}

impl Default for WindowOptions {
    fn default() -> Self {
        Self {
            title: "term".into(),
            width: 960.0,
            height: 600.0,
            transparent: true,
            blur: true,
            decorations: Decorations::Minimal,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct PlatformWake;

pub fn make_waker(proxy: &EventLoopProxy<PlatformWake>) -> Waker {
    let proxy = proxy.clone();
    Waker::new(move || {
        let _ = proxy.send_event(PlatformWake);
    })
}

pub fn create_window(
    event_loop: &ActiveEventLoop,
    opts: &WindowOptions,
) -> Result<Arc<Window>, String> {
    let mut attrs = WindowAttributes::default()
        .with_title(opts.title.clone())
        .with_inner_size(LogicalSize::new(opts.width, opts.height))
        .with_transparent(opts.transparent)
        .with_blur(opts.blur)
        .with_decorations(opts.decorations != Decorations::None);
    attrs = apply_platform_decorations(attrs, opts.decorations);

    let window = event_loop
        .create_window(attrs)
        .map_err(|e| format!("create window: {e}"))?;
    window.set_ime_allowed(true);
    Ok(Arc::new(window))
}

#[cfg(target_os = "macos")]
fn apply_platform_decorations(
    attrs: WindowAttributes,
    decorations: Decorations,
) -> WindowAttributes {
    use winit::platform::macos::WindowAttributesExtMacOS;
    if decorations == Decorations::Minimal {
        attrs
            .with_titlebar_transparent(true)
            .with_fullsize_content_view(true)
            .with_title_hidden(true)
    } else {
        attrs
    }
}

#[cfg(target_os = "macos")]
fn top_inset(window: &Window, decorations: Decorations) -> f32 {
    use objc2::rc::Retained;
    use objc2_app_kit::NSView;
    use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
    if decorations != Decorations::Minimal {
        return 0.0;
    }
    let Ok(handle) = window.window_handle() else {
        return 0.0;
    };
    let RawWindowHandle::AppKit(h) = handle.as_raw() else {
        return 0.0;
    };
    let view: Option<Retained<NSView>> = unsafe { Retained::retain(h.ns_view.as_ptr().cast()) };
    let Some(ns_window) = view.and_then(|v| v.window()) else {
        return 0.0;
    };
    let layout_h = unsafe { ns_window.contentLayoutRect() }.size.height;
    (ns_window.frame().size.height - layout_h) as f32
}

#[cfg(not(target_os = "macos"))]
fn top_inset(_window: &Window, _decorations: Decorations) -> f32 {
    0.0
}

#[cfg(not(target_os = "macos"))]
fn apply_platform_decorations(
    attrs: WindowAttributes,
    _decorations: Decorations,
) -> WindowAttributes {
    attrs
}

pub struct GpuSurface {
    pub surface: wgpu::Surface<'static>,
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
    pub config: wgpu::SurfaceConfiguration,
    pub window: Arc<Window>,
}

impl GpuSurface {
    pub fn new(window: Arc<Window>) -> Result<Self, String> {
        let instance = wgpu::Instance::default();
        let surface = instance
            .create_surface(Arc::clone(&window))
            .map_err(|e| format!("create surface: {e}"))?;
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            force_fallback_adapter: false,
            compatible_surface: Some(&surface),
        }))
        .or_else(|_| {
            pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::LowPower,
                force_fallback_adapter: true,
                compatible_surface: Some(&surface),
            }))
        })
        .map_err(|e| format!("request adapter: {e}"))?;
        let (device, queue) =
            pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default()))
                .map_err(|e| format!("request device: {e}"))?;

        let caps = surface.get_capabilities(&adapter);
        let format = caps
            .formats
            .iter()
            .copied()
            .find(|f| f.is_srgb())
            .or_else(|| caps.formats.first().copied())
            .ok_or_else(|| "surface has no supported formats".to_string())?;
        let alpha_mode = [
            wgpu::CompositeAlphaMode::PreMultiplied,
            wgpu::CompositeAlphaMode::PostMultiplied,
            wgpu::CompositeAlphaMode::Inherit,
            wgpu::CompositeAlphaMode::Auto,
            wgpu::CompositeAlphaMode::Opaque,
        ]
        .into_iter()
        .find(|m| caps.alpha_modes.contains(m))
        .unwrap_or(wgpu::CompositeAlphaMode::Opaque);

        let size = window.inner_size();
        let config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format,
            width: size.width.max(1),
            height: size.height.max(1),
            present_mode: wgpu::PresentMode::Fifo,
            alpha_mode,
            view_formats: vec![],
            desired_maximum_frame_latency: 2,
        };
        surface.configure(&device, &config);

        Ok(Self {
            surface,
            device,
            queue,
            config,
            window,
        })
    }

    pub fn format(&self) -> wgpu::TextureFormat {
        self.config.format
    }

    pub fn size_px(&self) -> (u32, u32) {
        (self.config.width, self.config.height)
    }

    pub fn scale(&self) -> f32 {
        self.window.scale_factor() as f32
    }

    pub fn resize(&mut self, size: PhysicalSize<u32>) -> bool {
        if !size_changed(self.size_px(), size) {
            return false;
        }
        self.config.width = size.width;
        self.config.height = size.height;
        self.surface.configure(&self.device, &self.config);
        true
    }

    pub fn render_frame(
        &mut self,
        draw: impl FnOnce(&wgpu::TextureView, (u32, u32), f32) -> bool,
    ) -> Result<(), String> {
        let frame = match self.surface.get_current_texture() {
            Ok(f) => f,
            Err(wgpu::SurfaceError::Lost | wgpu::SurfaceError::Outdated) => {
                self.surface.configure(&self.device, &self.config);
                self.window.request_redraw();
                return Ok(());
            }
            Err(wgpu::SurfaceError::Timeout) => return Ok(()),
            Err(e) => return Err(format!("surface texture: {e}")),
        };
        let view = frame
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());
        let needs_redraw = draw(&view, self.size_px(), self.scale());
        frame.present();
        if needs_redraw {
            self.window.request_redraw();
        }
        Ok(())
    }
}

pub struct WindowContext<'a> {
    pub gpu: &'a mut GpuSurface,
    pub waker: &'a Waker,
    pub should_exit: bool,
    pub top_inset: f32,
}

impl WindowContext<'_> {
    pub fn request_redraw(&self) {
        self.gpu.window.request_redraw();
    }

    pub fn set_title(&self, title: &str) {
        self.gpu.window.set_title(title);
    }

    pub fn set_blur(&self, blur: bool) {
        self.gpu.window.set_blur(blur);
    }

    pub fn focus_window(&self) {
        self.gpu.window.set_minimized(false);
        self.gpu.window.focus_window();
    }

    pub fn set_ime_cursor_area(&self, pos: Point, size: Size) {
        self.gpu.window.set_ime_cursor_area(
            LogicalPosition::new(pos.x, pos.y),
            LogicalSize::new(size.w, size.h),
        );
    }

    pub fn exit(&mut self) {
        self.should_exit = true;
    }
}

pub trait PlatformApp {
    fn init(&mut self, ctx: &mut WindowContext<'_>);
    fn on_event(&mut self, ev: Event, ctx: &mut WindowContext<'_>);
    fn on_redraw(&mut self, view: &wgpu::TextureView, size_px: (u32, u32), scale: f32) -> bool;
    fn on_wake(&mut self, _ctx: &mut WindowContext<'_>) {}
}

pub fn run<A: PlatformApp>(opts: WindowOptions, app: A) -> Result<(), String> {
    let event_loop = EventLoop::<PlatformWake>::with_user_event()
        .build()
        .map_err(|e| format!("event loop: {e}"))?;
    let waker = make_waker(&event_loop.create_proxy());
    let mut runner = Runner {
        opts,
        app,
        waker,
        gpu: None,
        top_inset: 0.0,
        scale: 1.0,
        mods: ModifiersState::empty(),
        cursor: Point::new(0.0, 0.0),
        error: None,
    };
    event_loop
        .run_app(&mut runner)
        .map_err(|e| format!("event loop run: {e}"))?;
    if let Some(err) = runner.error {
        return Err(err);
    }
    Ok(())
}

struct Runner<A> {
    opts: WindowOptions,
    app: A,
    waker: Waker,
    gpu: Option<GpuSurface>,
    top_inset: f32,
    scale: f64,
    mods: ModifiersState,
    cursor: Point,
    error: Option<String>,
}

impl<A: PlatformApp> ApplicationHandler<PlatformWake> for Runner<A> {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.gpu.is_some() {
            return;
        }
        let window = match create_window(event_loop, &self.opts) {
            Ok(w) => w,
            Err(e) => {
                self.error = Some(e);
                event_loop.exit();
                return;
            }
        };
        let mut gpu = match GpuSurface::new(window) {
            Ok(g) => g,
            Err(e) => {
                self.error = Some(e);
                event_loop.exit();
                return;
            }
        };
        self.top_inset = top_inset(&gpu.window, self.opts.decorations);
        let mut ctx = WindowContext {
            gpu: &mut gpu,
            waker: &self.waker,
            should_exit: false,
            top_inset: self.top_inset,
        };
        self.app.init(&mut ctx);
        let exit = ctx.should_exit;
        self.scale = gpu.window.scale_factor();
        gpu.window.request_redraw();
        self.gpu = Some(gpu);
        if exit {
            event_loop.exit();
        }
    }

    fn user_event(&mut self, event_loop: &ActiveEventLoop, _: PlatformWake) {
        let Some(gpu) = self.gpu.as_mut() else {
            return;
        };
        let mut ctx = WindowContext {
            gpu,
            waker: &self.waker,
            should_exit: false,
            top_inset: self.top_inset,
        };
        self.app.on_wake(&mut ctx);
        if ctx.should_exit {
            event_loop.exit();
        }
    }

    fn window_event(
        &mut self,
        event_loop: &ActiveEventLoop,
        _window_id: WindowId,
        event: WindowEvent,
    ) {
        let Some(gpu) = self.gpu.as_mut() else {
            return;
        };
        let mut ctx = WindowContext {
            gpu,
            waker: &self.waker,
            should_exit: false,
            top_inset: self.top_inset,
        };

        match event {
            WindowEvent::CloseRequested => {
                ctx.should_exit = true;
            }
            WindowEvent::Resized(size) => {
                if ctx.gpu.resize(size) {
                    ctx.gpu.window.request_redraw();
                }
            }
            WindowEvent::ScaleFactorChanged { scale_factor, .. } => {
                let inner = ctx.gpu.window.inner_size();
                if evaluate_scale_change(&mut self.scale, scale_factor, ctx.gpu.resize(inner)) {
                    ctx.gpu.window.request_redraw();
                }
            }
            WindowEvent::ModifiersChanged(m) => {
                self.mods = m.state();
            }
            WindowEvent::KeyboardInput { event, .. } => {
                for ev in from_winit_key_event(&event, self.mods) {
                    self.app.on_event(ev, &mut ctx);
                }
            }
            WindowEvent::Ime(ime) => {
                if let Some(ev) = translate_ime(ime) {
                    self.app.on_event(ev, &mut ctx);
                }
            }
            WindowEvent::Focused(focused) => {
                self.app.on_event(Event::Focus(focused), &mut ctx);
            }
            WindowEvent::CursorMoved { position, .. } => {
                let pos = translate_cursor(position, ctx.gpu.window.scale_factor());
                self.cursor = pos;
                let ev = Event::Mouse(MouseEvent {
                    pos,
                    kind: MouseKind::Move,
                    mods: translate_mods(self.mods),
                });
                self.app.on_event(ev, &mut ctx);
            }
            WindowEvent::CursorEntered { .. } => {
                let ev = Event::Mouse(MouseEvent {
                    pos: self.cursor,
                    kind: MouseKind::Enter,
                    mods: translate_mods(self.mods),
                });
                self.app.on_event(ev, &mut ctx);
            }
            WindowEvent::CursorLeft { .. } => {
                let ev = Event::Mouse(MouseEvent {
                    pos: self.cursor,
                    kind: MouseKind::Leave,
                    mods: translate_mods(self.mods),
                });
                self.app.on_event(ev, &mut ctx);
            }
            WindowEvent::MouseInput { state, button, .. } => {
                if state == ElementState::Pressed
                    && button == MouseButton::Left
                    && self.cursor.y < self.top_inset
                {
                    let _ = ctx.gpu.window.drag_window();
                    return;
                }
                if let Some(ev) = translate_mouse_input(self.cursor, state, button, self.mods) {
                    self.app.on_event(ev, &mut ctx);
                }
            }
            WindowEvent::MouseWheel { delta, .. } => {
                let scale = ctx.gpu.window.scale_factor();
                let ev = translate_wheel(self.cursor, delta, scale, self.mods);
                self.app.on_event(ev, &mut ctx);
            }
            WindowEvent::RedrawRequested => {
                if let Err(e) = ctx
                    .gpu
                    .render_frame(|view, size_px, scale| self.app.on_redraw(view, size_px, scale))
                {
                    self.error = Some(e);
                    ctx.should_exit = true;
                }
            }
            _ => {}
        }

        if ctx.should_exit {
            event_loop.exit();
        }
    }
}

fn size_changed(current: (u32, u32), next: PhysicalSize<u32>) -> bool {
    next.width > 0 && next.height > 0 && current != (next.width, next.height)
}

fn evaluate_scale_change(current_scale: &mut f64, next_scale: f64, resized: bool) -> bool {
    let scaled = next_scale.is_finite()
        && next_scale > 0.0
        && (*current_scale - next_scale).abs() > f64::EPSILON;
    if scaled {
        *current_scale = next_scale;
    }
    resized || scaled
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resize_redraws_only_on_non_zero_size_change() {
        assert!(!size_changed((960, 600), PhysicalSize::new(960, 600)));
        assert!(!size_changed((960, 600), PhysicalSize::new(0, 600)));
        assert!(!size_changed((960, 600), PhysicalSize::new(960, 0)));
        assert!(size_changed((960, 600), PhysicalSize::new(961, 600)));
        assert!(size_changed((960, 600), PhysicalSize::new(960, 601)));
    }

    #[test]
    fn scale_change_redraws_only_when_scale_or_size_changes() {
        let mut scale = 1.0;
        assert!(!evaluate_scale_change(&mut scale, 1.0, false));
        assert_eq!(scale, 1.0);

        assert!(evaluate_scale_change(&mut scale, 1.0, true));
        assert_eq!(scale, 1.0);

        assert!(evaluate_scale_change(&mut scale, 2.0, false));
        assert_eq!(scale, 2.0);

        assert!(!evaluate_scale_change(&mut scale, 2.0, false));
        assert!(!evaluate_scale_change(&mut scale, 0.0, false));
        assert!(!evaluate_scale_change(&mut scale, f64::NAN, false));
    }
}
