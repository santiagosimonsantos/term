mod app;

use std::path::Path;
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, OnceLock};
use std::time::Instant;

use app::{App, log};
use term_config::FontConfig;
use term_core::{Command, Effect, Event, Module, Size, Waker};
use term_ipc::{Request, Server};
use term_platform::{Clipboard, Decorations, Notifier, PlatformApp, WindowContext, WindowOptions};
use term_render::{Fonts, Renderer};

#[cfg_attr(not(feature = "script"), allow(unused_variables))]
fn modules(config_dir: &Path) -> Vec<Box<dyn Module>> {
    vec![
        #[cfg(feature = "tabs")]
        Box::new(mod_tabs::TabsModule),
        #[cfg(feature = "mod-shell")]
        Box::new(mod_shell::ShellModule::default()),
        #[cfg(feature = "sidebar")]
        Box::new(mod_sidebar::SidebarModule),
        #[cfg(feature = "statusbar")]
        Box::new(mod_statusbar::StatusbarModule),
        #[cfg(feature = "agents")]
        Box::new(mod_agents::AgentsModule::default()),
        #[cfg(feature = "inbox")]
        Box::new(mod_inbox::InboxModule::default()),
        #[cfg(feature = "usage")]
        Box::new(mod_usage::UsageModule::default()),
        #[cfg(feature = "video")]
        Box::new(mod_video::VideoModule::default()),
        #[cfg(feature = "script")]
        Box::new(mod_script::ScriptModule::new(config_dir.join("init.lua"))),
    ]
}

struct Gui {
    app: App,
    renderer: Option<Renderer>,
    clipboard: Option<Clipboard>,
    notifier: Notifier,
    requests: Receiver<Request>,
    config_dirty: Arc<AtomicBool>,
    wake_slot: Arc<OnceLock<Waker>>,
    debug: Option<Instant>,
    frames: u64,
    requested: bool,
    _server: Option<Server>,
    _watcher: Option<term_config::Watcher>,
}

fn fonts(f: &FontConfig) -> Fonts {
    Fonts::new(f.family.clone(), f.size, f.line_height)
}

impl Gui {
    fn settle(&mut self, ctx: &mut WindowContext<'_>) {
        for _ in 0..8 {
            let out = self.app.take_outbox();
            if out.is_empty() {
                break;
            }
            for e in out {
                self.platform_effect(e);
            }
        }
        if self.app.should_exit() {
            ctx.exit();
            return;
        }
        if self.app.needs_frame() {
            self.requested = true;
            ctx.request_redraw();
        }
    }

    fn platform_effect(&mut self, e: Effect) {
        if let Effect::Notify { title, body, slot } = &e {
            if let Err(err) = self.notifier.notify(title, body, *slot) {
                log(&err);
            }
            return;
        }
        let Some(cb) = self.clipboard.as_mut() else {
            return;
        };
        match e {
            Effect::CopyToClipboard(text) => {
                if let Err(err) = cb.set_text(&text) {
                    log(&err);
                }
            }
            Effect::RequestPaste => match cb.get_text() {
                Ok(text) => self.app.paste(text),
                Err(err) => log(&err),
            },
            _ => {}
        }
    }
}

impl PlatformApp for Gui {
    fn init(&mut self, ctx: &mut WindowContext<'_>) {
        let _ = self.wake_slot.set(ctx.waker.clone());
        let gpu = &ctx.gpu;
        self.renderer = Some(Renderer::new(
            &gpu.device,
            &gpu.queue,
            gpu.format(),
            fonts(&self.app.font()),
        ));
        self.app.set_top_inset(ctx.top_inset);
        self.clipboard = Clipboard::new().map_err(|e| log(&e)).ok();
        self.on_wake(ctx);
    }

    fn on_event(&mut self, ev: Event, ctx: &mut WindowContext<'_>) {
        self.app.input(ev);
        self.settle(ctx);
    }

    fn on_wake(&mut self, ctx: &mut WindowContext<'_>) {
        if self
            ._server
            .as_ref()
            .is_some_and(Server::shutdown_requested)
        {
            ctx.exit();
            return;
        }
        if self.config_dirty.swap(false, Ordering::SeqCst) {
            let old = self.app.config().window.clone();
            self.app.reload_config();
            let new = &self.app.config().window;
            if new.blur != old.blur {
                ctx.set_blur(new.blur);
            }
            if new.decorations != old.decorations {
                log("window.decorations requires restart");
            }
        }
        self.app.serve(&self.requests);
        for slot in self.notifier.take_clicks() {
            let focus = Command::new("pane.focus", vec![slot.0.to_string()]);
            if let Err(err) = self.app.run(focus) {
                log(&err);
            }
            ctx.focus_window();
        }
        self.app.sync_woken_components();
        self.settle(ctx);
    }

    fn on_redraw(&mut self, view: &wgpu::TextureView, size_px: (u32, u32), scale: f32) -> bool {
        let Some(r) = self.renderer.as_mut() else {
            return false;
        };
        r.set_fonts(fonts(&self.app.font()));
        let size = Size::new(size_px.0 as f32 / scale, size_px.1 as f32 / scale);
        let scene = self.app.frame(size);
        let out = r.render(&scene, view, size_px, scale);
        self.frames += 1;
        if let Some(t0) = self.debug {
            log(&format!(
                "frame {} at {:.2}s by {} components_drawn {}",
                self.frames,
                t0.elapsed().as_secs_f32(),
                if self.requested { "app" } else { "platform" },
                self.app.drawn
            ));
        }
        self.requested = out.needs_redraw;
        out.needs_redraw
    }
}

fn main() -> ExitCode {
    let debug = std::env::var_os("TERM_DEBUG").map(|_| Instant::now());
    let dir = term_platform::config_dir();
    let wake_slot = Arc::new(OnceLock::<Waker>::new());
    let waker = {
        let slot = wake_slot.clone();
        Waker::new(move || {
            if let Some(w) = slot.get() {
                w.wake();
            }
        })
    };
    let mut app = App::new(
        modules(&dir),
        term_config::load(&dir),
        dir.clone(),
        waker.clone(),
    );

    let (tx, requests) = mpsc::channel();
    let state = term_ipc::default_state_dir();
    let socket = state
        .as_ref()
        .map(|d| d.join(format!("term-{}.sock", std::process::id())));
    // SAFETY: no other thread exists yet; the server below is the first one we spawn.
    match &socket {
        Some(p) => unsafe { std::env::set_var(term_ipc::SOCKET_ENV, p) },
        None => unsafe { std::env::remove_var(term_ipc::SOCKET_ENV) },
    }
    let server = state
        .ok_or_else(|| "no state directory (HOME unset)".to_string())
        .and_then(|d| {
            Server::start(&d, app.command_specs(), tx, waker.clone()).map_err(|e| e.to_string())
        });
    match &server {
        Ok(s) if Some(s.socket_path()) != socket.as_deref() => {
            log("control socket path differs from TERM_SOCKET")
        }
        Ok(_) => {}
        Err(e) => log(&format!("control socket: {e}")),
    }
    app.set_cell(term_render::cell_size(&fonts(&app.font())));
    app.start();

    let config_dirty = Arc::new(AtomicBool::new(false));
    let watcher = dir.is_dir().then(|| {
        let (flag, w) = (config_dirty.clone(), waker.clone());
        let watcher = term_config::watch(
            &dir,
            Waker::new(move || {
                flag.store(true, Ordering::SeqCst);
                w.wake();
            }),
        );
        if let Some(e) = watcher.error() {
            log(e);
        }
        watcher
    });

    let window = &app.config().window;
    let opts = WindowOptions {
        blur: window.blur,
        decorations: match window.decorations {
            term_config::Decorations::Full => Decorations::Full,
            term_config::Decorations::Minimal => Decorations::Minimal,
            term_config::Decorations::None => Decorations::None,
        },
        ..WindowOptions::default()
    };
    let gui = Gui {
        app,
        renderer: None,
        clipboard: None,
        notifier: Notifier::new(waker.clone()),
        requests,
        config_dirty,
        wake_slot,
        debug,
        frames: 0,
        requested: false,
        _server: server.ok(),
        _watcher: watcher,
    };
    match term_platform::run(opts, gui) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            log(&e);
            ExitCode::FAILURE
        }
    }
}
