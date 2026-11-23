use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use serde_json::Value;
use term_core::{
    CellAttrs, CellGrid, Component, Ctx, Event, Handled, Key, KeyEvent, Mods, NamedKey, Point,
    Prim, Rect, Scene, Size, TextStyle, Theme, Waker, Weight,
};
use term_vt::{CursorShape, Palette, Vt};
use term_widgets::{Badge, TextMetrics, draw_badge, truncate_ellipsis};

use crate::cast::{CastEventKind, CastRecording};

const DEFAULT_CELL_WIDTH: f32 = 8.0;
const DEFAULT_CELL_HEIGHT: f32 = 16.0;
const SEEK_STEP_SECS: f64 = 5.0;
const MIN_SPEED: f64 = 0.25;
const MAX_SPEED: f64 = 4.0;
const MIN_WAIT: Duration = Duration::from_micros(100);
const BADGE_MARGIN: f32 = 8.0;

pub trait Clock: Send + Sync {
    fn now(&self) -> Duration;
}

pub struct SystemClock {
    origin: Instant,
}

impl SystemClock {
    pub fn new() -> Self {
        Self {
            origin: Instant::now(),
        }
    }
}

impl Default for SystemClock {
    fn default() -> Self {
        Self::new()
    }
}

impl Clock for SystemClock {
    fn now(&self) -> Duration {
        self.origin.elapsed()
    }
}

#[derive(Clone, Default)]
pub struct ManualClock(Arc<Mutex<Duration>>);

impl ManualClock {
    pub fn new(at: Duration) -> Self {
        Self(Arc::new(Mutex::new(at)))
    }

    pub fn advance(&self, delta: Duration) {
        let mut guard = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        *guard = guard.saturating_add(delta);
    }

    pub fn set(&self, at: Duration) {
        let mut guard = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        *guard = at;
    }
}

impl Clock for ManualClock {
    fn now(&self) -> Duration {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlaybackState {
    Playing,
    Paused,
    Ended,
}

pub struct CastEngine {
    recording: CastRecording,
    vt: Vt,
    next_index: usize,
    position: Duration,
    anchor_wall: Duration,
    speed: f64,
    state: PlaybackState,
    damaged: bool,
}

impl CastEngine {
    pub fn new(recording: CastRecording, start_wall: Duration) -> Self {
        let vt = Vt::new(recording.cols, recording.rows, 0);
        let mut engine = Self {
            recording,
            vt,
            next_index: 0,
            position: Duration::ZERO,
            anchor_wall: start_wall,
            speed: 1.0,
            state: PlaybackState::Playing,
            damaged: true,
        };
        engine.advance(start_wall);
        engine.damaged = true;
        engine
    }

    pub fn state(&self) -> PlaybackState {
        self.state
    }

    pub fn speed(&self) -> f64 {
        self.speed
    }

    pub fn duration(&self) -> Duration {
        self.recording.duration
    }

    pub fn position(&self, now: Duration) -> Duration {
        if self.state != PlaybackState::Playing {
            return self.position;
        }
        let wall_delta = now.saturating_sub(self.anchor_wall);
        let media_delta = Duration::from_secs_f64((wall_delta.as_secs_f64() * self.speed).max(0.0));
        self.position
            .saturating_add(media_delta)
            .min(self.recording.duration)
    }

    pub fn advance(&mut self, now: Duration) -> bool {
        if self.state != PlaybackState::Playing {
            return false;
        }
        let target = self.position(now);
        let mut changed = false;
        while let Some(ev) = self.recording.events.get(self.next_index) {
            if ev.time > target {
                break;
            }
            apply_event(&mut self.vt, &ev.kind);
            self.next_index += 1;
            changed = true;
        }
        if self.next_index >= self.recording.events.len() {
            self.position = self.recording.duration;
            self.anchor_wall = now;
            self.state = PlaybackState::Ended;
            changed = true;
        }
        if changed {
            self.damaged = true;
        }
        changed
    }

    pub fn next_wake_delay(&self, now: Duration) -> Option<Duration> {
        if self.state != PlaybackState::Playing {
            return None;
        }
        let Some(next) = self.recording.events.get(self.next_index) else {
            return Some(Duration::ZERO);
        };
        let media_now = self.position(now);
        if next.time <= media_now {
            return Some(Duration::ZERO);
        }
        let media_rem = next.time.saturating_sub(media_now);
        let wall_secs = (media_rem.as_secs_f64() / self.speed).max(0.0);
        Some(Duration::from_secs_f64(wall_secs).max(MIN_WAIT))
    }

    pub fn toggle_pause(&mut self, now: Duration) {
        match self.state {
            PlaybackState::Playing => {
                self.advance(now);
                if self.state == PlaybackState::Playing {
                    self.position = self.position(now);
                    self.anchor_wall = now;
                    self.state = PlaybackState::Paused;
                    self.damaged = true;
                }
            }
            PlaybackState::Paused => {
                self.anchor_wall = now;
                self.state = if self.next_index >= self.recording.events.len() {
                    PlaybackState::Ended
                } else {
                    PlaybackState::Playing
                };
                self.damaged = true;
            }
            PlaybackState::Ended => {
                self.seek_to(Duration::ZERO, now);
                if self.next_index < self.recording.events.len() {
                    self.state = PlaybackState::Playing;
                }
            }
        }
    }

    pub fn seek_by(&mut self, delta_secs: f64, now: Duration) {
        let current = self.position(now).as_secs_f64();
        let max_secs = self.recording.duration.as_secs_f64();
        let target = Duration::from_secs_f64((current + delta_secs).clamp(0.0, max_secs));
        self.seek_to(target, now);
    }

    pub fn seek_to(&mut self, target: Duration, now: Duration) {
        let clamped = target.min(self.recording.duration);
        let mut vt = Vt::new(self.recording.cols, self.recording.rows, 0);
        let mut idx = 0;
        while let Some(ev) = self.recording.events.get(idx) {
            if ev.time > clamped {
                break;
            }
            apply_event(&mut vt, &ev.kind);
            idx += 1;
        }
        self.vt = vt;
        self.next_index = idx;
        self.position = clamped;
        self.anchor_wall = now;
        if self.next_index >= self.recording.events.len() {
            self.state = PlaybackState::Ended;
        } else if self.state == PlaybackState::Ended {
            self.state = PlaybackState::Playing;
        }
        self.damaged = true;
    }

    pub fn set_speed(&mut self, factor: f64, now: Duration) {
        if self.state == PlaybackState::Playing {
            self.advance(now);
        }
        let clamped = factor.clamp(MIN_SPEED, MAX_SPEED);
        if (clamped - self.speed).abs() <= f64::EPSILON {
            return;
        }
        self.position = self.position(now);
        self.anchor_wall = now;
        self.speed = clamped;
        self.damaged = true;
    }

    pub fn faster(&mut self, now: Duration) {
        self.set_speed(self.speed * 2.0, now);
    }

    pub fn slower(&mut self, now: Duration) {
        self.set_speed(self.speed * 0.5, now);
    }

    pub fn grid(&self, palette: &Palette) -> CellGrid {
        self.vt.grid(palette)
    }

    pub fn cursor(&self) -> Option<(u16, u16, CursorShape)> {
        self.vt.cursor()
    }

    pub fn damaged(&self) -> bool {
        self.damaged || self.vt.damaged()
    }

    pub fn clear_damage(&mut self) {
        self.damaged = false;
        self.vt.clear_damage();
    }

    pub fn mark_damaged(&mut self) {
        self.damaged = true;
    }
}

fn apply_event(vt: &mut Vt, kind: &CastEventKind) {
    match kind {
        CastEventKind::Output(bytes) => vt.feed(bytes),
        CastEventKind::Resize { cols, rows } => vt.resize(*cols, *rows),
    }
}

struct SharedState {
    engine: CastEngine,
    stop: bool,
}

struct LiveCast {
    shared: Arc<(Mutex<SharedState>, Condvar)>,
    clock: Arc<dyn Clock>,
    thread: Option<JoinHandle<()>>,
}

impl Drop for LiveCast {
    fn drop(&mut self) {
        {
            let mut guard = self.shared.0.lock().unwrap_or_else(PoisonError::into_inner);
            guard.stop = true;
            self.shared.1.notify_all();
        }
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }
}

enum CastBody {
    Live(LiveCast),
    Error { message: String, damaged: bool },
}

pub struct Cast {
    body: CastBody,
    cell_size: Size,
}

impl Cast {
    pub fn from_config(config: &Value, waker: Waker) -> (Self, String) {
        let cell_size = parsed_cell_size(config)
            .unwrap_or_else(|| Size::new(DEFAULT_CELL_WIDTH, DEFAULT_CELL_HEIGHT));
        let Some(raw_file) = config.get("file").and_then(Value::as_str) else {
            return (
                Self::error("falta la ruta del fichero .cast".into(), cell_size),
                "cast".into(),
            );
        };
        let path = expand_home(raw_file);
        let fallback_title = path
            .file_name()
            .and_then(|n| n.to_str())
            .filter(|s| !s.is_empty())
            .unwrap_or("cast")
            .to_owned();
        match CastRecording::from_file(&path) {
            Ok(recording) => {
                let title = recording.title.clone().unwrap_or(fallback_title);
                let clock = Arc::new(SystemClock::new());
                let cast = Self::with_clock(recording, clock, cell_size, Some(waker));
                (cast, title)
            }
            Err(err) => (Self::error(err, cell_size), fallback_title),
        }
    }

    pub fn with_clock(
        recording: CastRecording,
        clock: Arc<dyn Clock>,
        cell_size: Size,
        waker: Option<Waker>,
    ) -> Self {
        let engine = CastEngine::new(recording, clock.now());
        let shared = Arc::new((
            Mutex::new(SharedState {
                engine,
                stop: false,
            }),
            Condvar::new(),
        ));
        let thread =
            waker.and_then(|waker| spawn_clock_thread(shared.clone(), clock.clone(), waker));
        Self {
            body: CastBody::Live(LiveCast {
                shared,
                clock,
                thread,
            }),
            cell_size,
        }
    }

    pub fn error(message: String, cell_size: Size) -> Self {
        Self {
            body: CastBody::Error {
                message,
                damaged: true,
            },
            cell_size,
        }
    }

    pub fn tick(&mut self) -> bool {
        let CastBody::Live(live) = &self.body else {
            return false;
        };
        let mut guard = live.shared.0.lock().unwrap_or_else(PoisonError::into_inner);
        guard.engine.advance(live.clock.now())
    }

    pub fn grid(&self, theme: &Theme) -> Option<CellGrid> {
        let CastBody::Live(live) = &self.body else {
            return None;
        };
        let guard = live.shared.0.lock().unwrap_or_else(PoisonError::into_inner);
        Some(guard.engine.grid(&vt_palette(theme)))
    }

    pub fn state(&self) -> Option<PlaybackState> {
        let CastBody::Live(live) = &self.body else {
            return None;
        };
        let guard = live.shared.0.lock().unwrap_or_else(PoisonError::into_inner);
        Some(guard.engine.state())
    }

    pub fn speed(&self) -> Option<f64> {
        let CastBody::Live(live) = &self.body else {
            return None;
        };
        let guard = live.shared.0.lock().unwrap_or_else(PoisonError::into_inner);
        Some(guard.engine.speed())
    }

    pub fn next_wake_delay(&self) -> Option<Duration> {
        let CastBody::Live(live) = &self.body else {
            return None;
        };
        let guard = live.shared.0.lock().unwrap_or_else(PoisonError::into_inner);
        guard.engine.next_wake_delay(live.clock.now())
    }

    fn handle_key(&mut self, key: KeyEvent) -> Handled {
        if !key.pressed {
            return Handled::No;
        }
        let CastBody::Live(live) = &self.body else {
            return Handled::No;
        };
        let plain = key.mods == Mods::NONE;
        let plain_or_shift = key.mods == Mods::NONE || key.mods == Mods::SHIFT;
        let action = match key.key {
            Key::Named(NamedKey::Space) if plain => {
                if key.repeat {
                    return Handled::Yes;
                }
                KeyAction::TogglePause
            }
            Key::Named(NamedKey::Left) if plain => KeyAction::Seek(-SEEK_STEP_SECS),
            Key::Named(NamedKey::Right) if plain => KeyAction::Seek(SEEK_STEP_SECS),
            Key::Char('+') | Key::Char('=') if plain_or_shift => KeyAction::Faster,
            Key::Char('-') if plain_or_shift => KeyAction::Slower,
            _ => return Handled::No,
        };
        let now = live.clock.now();
        {
            let mut guard = live.shared.0.lock().unwrap_or_else(PoisonError::into_inner);
            match action {
                KeyAction::TogglePause => guard.engine.toggle_pause(now),
                KeyAction::Seek(delta) => guard.engine.seek_by(delta, now),
                KeyAction::Faster => guard.engine.faster(now),
                KeyAction::Slower => guard.engine.slower(now),
            }
            live.shared.1.notify_all();
        }
        Handled::Yes
    }
}

enum KeyAction {
    TogglePause,
    Seek(f64),
    Faster,
    Slower,
}

impl Component for Cast {
    fn on_event(&mut self, ev: &Event, _cx: &mut Ctx) -> Handled {
        match ev {
            Event::Key(key) => self.handle_key(*key),
            Event::Bus(bus) if bus.name == "app.sync" => Handled::Yes,
            Event::Bus(bus) if bus.name == "font.changed" => {
                if let Some(cell) = parsed_cell_size(&bus.payload)
                    && cell != self.cell_size
                {
                    self.cell_size = cell;
                    match &mut self.body {
                        CastBody::Live(live) => {
                            live.shared
                                .0
                                .lock()
                                .unwrap_or_else(PoisonError::into_inner)
                                .engine
                                .mark_damaged();
                        }
                        CastBody::Error { damaged, .. } => *damaged = true,
                    }
                }
                Handled::Yes
            }
            _ => Handled::No,
        }
    }

    fn draw(&mut self, area: Rect, scene: &mut Scene, theme: &Theme) {
        let metrics = TextMetrics::new(self.cell_size.w, self.cell_size.h);
        match &mut self.body {
            CastBody::Error { message, damaged } => {
                scene.clipped(area, |scene| {
                    scene.rect(area, theme.color("terminal.background"));
                    let pad = 16.0;
                    let max_w = (area.w - pad * 2.0).max(0.0);
                    let title = truncate_ellipsis(
                        "No se pudo abrir la grabación",
                        max_w,
                        metrics.cell_width,
                    );
                    if !title.is_empty() {
                        scene.text(
                            Point::new(area.x + pad, area.y + pad),
                            title,
                            TextStyle {
                                family: None,
                                size: metrics.font_size(),
                                weight: Weight::Bold,
                                italic: false,
                                color: theme.color("ui.fg"),
                            },
                        );
                    }
                    let detail = truncate_ellipsis(message, max_w, metrics.cell_width);
                    if !detail.is_empty() {
                        scene.text(
                            Point::new(area.x + pad, area.y + pad + metrics.cell_height * 1.5),
                            detail,
                            TextStyle {
                                family: None,
                                size: metrics.font_size(),
                                weight: Weight::Regular,
                                italic: false,
                                color: theme.color("ui.muted"),
                            },
                        );
                    }
                });
                *damaged = false;
            }
            CastBody::Live(live) => {
                let palette = vt_palette(theme);
                let now = live.clock.now();
                let (mut grid, cursor, state, speed, position, duration) = {
                    let mut guard = live.shared.0.lock().unwrap_or_else(PoisonError::into_inner);
                    let grid = guard.engine.grid(&palette);
                    let cursor = guard.engine.cursor();
                    let state = guard.engine.state();
                    let speed = guard.engine.speed();
                    let position = guard.engine.position(now);
                    let duration = guard.engine.duration();
                    guard.engine.clear_damage();
                    (grid, cursor, state, speed, position, duration)
                };
                grid.origin = Point::new(area.x, area.y);
                grid.cell = self.cell_size;
                if let Some((col, row, shape)) = cursor
                    && let Some(cell) = grid
                        .cells
                        .get_mut(usize::from(row) * usize::from(grid.cols) + usize::from(col))
                {
                    cell.bg = palette.cursor;
                    if shape == CursorShape::Underline {
                        cell.attrs = cell.attrs.union(CellAttrs::UNDERLINE);
                    }
                }
                let badge = status_label(state, speed, position, duration);
                scene.clipped(area, |scene| {
                    scene.push(Prim::Grid(grid));
                    if let Some(label) = badge.as_deref() {
                        draw_status_badge(scene, area, theme, metrics, label);
                    }
                });
            }
        }
    }

    fn damaged(&self) -> bool {
        match &self.body {
            CastBody::Error { damaged, .. } => *damaged,
            CastBody::Live(live) => live
                .shared
                .0
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .engine
                .damaged(),
        }
    }
}

fn spawn_clock_thread(
    shared: Arc<(Mutex<SharedState>, Condvar)>,
    clock: Arc<dyn Clock>,
    waker: Waker,
) -> Option<JoinHandle<()>> {
    thread::Builder::new()
        .name("cast-clock".into())
        .spawn(move || {
            loop {
                let mut guard = shared.0.lock().unwrap_or_else(PoisonError::into_inner);
                if guard.stop {
                    break;
                }
                let now = clock.now();
                let changed = guard.engine.advance(now);
                let delay = guard.engine.next_wake_delay(now);
                if changed {
                    drop(guard);
                    waker.wake();
                    continue;
                }
                match delay {
                    Some(Duration::ZERO) => continue,
                    Some(wait) => {
                        drop(shared.1.wait_timeout(guard, wait));
                    }
                    None => {
                        drop(shared.1.wait(guard));
                    }
                }
            }
        })
        .ok()
}

fn draw_status_badge(
    scene: &mut Scene,
    area: Rect,
    theme: &Theme,
    metrics: TextMetrics,
    label: &str,
) {
    let pad_x = (metrics.cell_width * 0.75).max(4.0);
    let max_w = (area.w - BADGE_MARGIN * 2.0).max(0.0);
    let w = (metrics.text_width(label) + pad_x * 2.0).min(max_w);
    let h = (metrics.cell_height + 4.0).min((area.h - BADGE_MARGIN * 2.0).max(0.0));
    if w <= 0.0 || h <= 0.0 {
        return;
    }
    let rect = Rect::new(
        area.x + area.w - w - BADGE_MARGIN,
        area.y + area.h - h - BADGE_MARGIN,
        w,
        h,
    );
    draw_badge(scene, rect, theme, metrics, &Badge { text: label });
}

fn status_label(
    state: PlaybackState,
    speed: f64,
    position: Duration,
    duration: Duration,
) -> Option<String> {
    match state {
        PlaybackState::Ended => {
            if (speed - 1.0).abs() > f64::EPSILON {
                Some(format!(
                    "Fin · {} · {}",
                    format_time(duration),
                    format_speed(speed)
                ))
            } else {
                Some(format!("Fin · {}", format_time(duration)))
            }
        }
        PlaybackState::Paused => Some(format!(
            "Pausa · {} / {} · {}",
            format_time(position),
            format_time(duration),
            format_speed(speed)
        )),
        PlaybackState::Playing => ((speed - 1.0).abs() > f64::EPSILON).then(|| format_speed(speed)),
    }
}

fn format_time(d: Duration) -> String {
    let secs = d.as_secs();
    format!("{}:{:02}", secs / 60, secs % 60)
}

fn format_speed(speed: f64) -> String {
    let s = if (speed.fract()).abs() <= 1e-6 {
        format!("{}", speed.round() as u64)
    } else if ((speed * 10.0).fract()).abs() <= 1e-6 {
        format!("{speed:.1}")
    } else {
        format!("{speed:.2}")
    };
    format!("{s}×")
}

pub fn vt_palette(theme: &Theme) -> Palette {
    let ansi = std::array::from_fn(|i| {
        let (group, index) = if i < 8 {
            ("terminal.ansi", i)
        } else {
            ("terminal.bright", i - 8)
        };
        theme.color(&format!("{group}.{index}"))
    });
    Palette {
        fg: theme.color("terminal.foreground"),
        bg: theme.color("terminal.background"),
        cursor: theme.color("terminal.cursor"),
        ansi,
    }
}

fn parsed_cell_size(value: &Value) -> Option<Size> {
    let w = value
        .get("cell_width")
        .and_then(Value::as_f64)
        .filter(|v| v.is_finite() && *v > 0.0)? as f32;
    let h = value
        .get("cell_height")
        .and_then(Value::as_f64)
        .filter(|v| v.is_finite() && *v > 0.0)? as f32;
    Some(Size::new(w, h))
}

fn expand_home(raw: &str) -> PathBuf {
    if (raw == "~" || raw.starts_with("~/"))
        && let Some(home) = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"))
    {
        let mut path = PathBuf::from(home);
        if let Some(rest) = raw.strip_prefix("~/") {
            path.push(rest);
        }
        return path;
    }
    Path::new(raw).to_path_buf()
}
