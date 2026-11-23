use std::io::{ErrorKind, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdout, Command as ProcessCommand, Stdio};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use serde_json::Value;
use term_core::{
    Component, Ctx, Event, Handled, Image, Key, KeyEvent, Mods, NamedKey, Prim, Rect, Scene, Size,
    Theme, Waker,
};
use term_widgets::TextMetrics;

use crate::player::{
    Clock, PlaybackState, SystemClock, draw_error_panel, draw_status_badge, expand_home,
    parsed_cell_size, status_label,
};

const DEFAULT_CELL_WIDTH: f32 = 8.0;
const DEFAULT_CELL_HEIGHT: f32 = 16.0;
const DEFAULT_FPS: f64 = 30.0;
const SEEK_STEP_SECS: f64 = 5.0;
const MIN_SPEED: f64 = 0.25;
const MAX_SPEED: f64 = 4.0;
const MIN_WAIT: Duration = Duration::from_micros(100);

#[derive(Clone, Debug, PartialEq)]
pub struct VideoMeta {
    pub width: u32,
    pub height: u32,
    pub fps: f64,
    pub duration: Duration,
}

#[derive(Clone, Debug)]
pub struct VideoBins {
    pub ffmpeg: String,
    pub ffprobe: String,
}

impl Default for VideoBins {
    fn default() -> Self {
        Self {
            ffmpeg: "ffmpeg".into(),
            ffprobe: "ffprobe".into(),
        }
    }
}

pub fn probe_video(ffprobe_bin: &str, path: &Path) -> Result<VideoMeta, String> {
    if !path.is_file() {
        return Err(format!("no existe el fichero {}", path.display()));
    }
    let output = ProcessCommand::new(ffprobe_bin)
        .args([
            "-v",
            "error",
            "-select_streams",
            "v:0",
            "-show_entries",
            "stream=width,height,r_frame_rate,avg_frame_rate,duration:format=duration",
            "-of",
            "json",
        ])
        .arg(path)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| {
            if e.kind() == ErrorKind::NotFound {
                format!("falta {ffprobe_bin} en PATH (instala ffmpeg)")
            } else {
                format!("no se pudo ejecutar {ffprobe_bin}: {e}")
            }
        })?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let msg = stderr.trim();
        if msg.is_empty() {
            return Err(format!("ffprobe falló al leer {}", path.display()));
        }
        return Err(format!("ffprobe: {msg}"));
    }
    parse_ffprobe_json(&output.stdout)
}

pub fn parse_ffprobe_json(bytes: &[u8]) -> Result<VideoMeta, String> {
    let root: Value =
        serde_json::from_slice(bytes).map_err(|e| format!("salida inválida de ffprobe: {e}"))?;
    let stream = root
        .get("streams")
        .and_then(Value::as_array)
        .and_then(|s| s.first())
        .ok_or_else(|| "el fichero no contiene pista de vídeo".to_owned())?;
    let width = stream
        .get("width")
        .and_then(Value::as_u64)
        .filter(|&w| w > 0)
        .and_then(|w| u32::try_from(w).ok())
        .ok_or_else(|| "anchura de vídeo inválida".to_owned())?;
    let height = stream
        .get("height")
        .and_then(Value::as_u64)
        .filter(|&h| h > 0)
        .and_then(|h| u32::try_from(h).ok())
        .ok_or_else(|| "altura de vídeo inválida".to_owned())?;
    let fps = parse_fps(stream.get("avg_frame_rate"))
        .or_else(|| parse_fps(stream.get("r_frame_rate")))
        .unwrap_or(DEFAULT_FPS);
    let duration_secs = parse_duration_secs(stream.get("duration"))
        .or_else(|| {
            root.get("format")
                .and_then(|f| parse_duration_secs(f.get("duration")))
        })
        .unwrap_or(0.0);
    Ok(VideoMeta {
        width,
        height,
        fps,
        duration: Duration::from_secs_f64(duration_secs),
    })
}

fn parse_fps(val: Option<&Value>) -> Option<f64> {
    let raw = val?.as_str()?;
    let (n, d) = raw.split_once('/')?;
    let num: f64 = n.trim().parse().ok()?;
    let den: f64 = d.trim().parse().ok()?;
    if !num.is_finite() || !den.is_finite() || num <= 0.0 || den <= 0.0 {
        return None;
    }
    let fps = num / den;
    (fps.is_finite() && fps > 0.0).then_some(fps)
}

fn parse_duration_secs(val: Option<&Value>) -> Option<f64> {
    let secs = match val? {
        Value::String(s) => s.trim().parse::<f64>().ok()?,
        Value::Number(n) => n.as_f64()?,
        _ => return None,
    };
    (secs.is_finite() && secs >= 0.0).then_some(secs)
}

pub fn fit_size(src_w: u32, src_h: u32, max_w: u32, max_h: u32) -> (u32, u32) {
    let max_w = max_w.max(2);
    let max_h = max_h.max(2);
    if src_w == 0 || src_h == 0 {
        return (max_w, max_h);
    }
    let scale = (max_w as f64 / src_w as f64).min(max_h as f64 / src_h as f64);
    let w = ((src_w as f64 * scale).floor() as u32).clamp(2, max_w);
    let h = ((src_h as f64 * scale).floor() as u32).clamp(2, max_h);
    (w, h)
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct RelaunchReq {
    seek: Duration,
    width: u32,
    height: u32,
}

struct VideoShared {
    meta: VideoMeta,
    state: PlaybackState,
    speed: f64,
    position: Duration,
    anchor_media: Duration,
    anchor_wall: Duration,
    target_size: Option<(u32, u32)>,
    relaunch: Option<RelaunchReq>,
    pending_steps: u64,
    generation: u64,
    current_frame: Option<Image>,
    error: Option<String>,
    damaged: bool,
    frames_read: u64,
    frames_dropped: u64,
    stop: bool,
}

impl VideoShared {
    fn new(meta: VideoMeta, start_wall: Duration) -> Self {
        Self {
            meta,
            state: PlaybackState::Playing,
            speed: 1.0,
            position: Duration::ZERO,
            anchor_media: Duration::ZERO,
            anchor_wall: start_wall,
            target_size: None,
            relaunch: None,
            pending_steps: 0,
            generation: 0,
            current_frame: None,
            error: None,
            damaged: true,
            frames_read: 0,
            frames_dropped: 0,
            stop: false,
        }
    }

    fn frame_period(&self) -> Duration {
        Duration::from_secs_f64((1.0 / self.meta.fps.max(1.0)).max(0.001))
    }

    fn media_now(&self, now: Duration) -> Duration {
        if self.state != PlaybackState::Playing {
            return self.position;
        }
        let wall_delta = now.saturating_sub(self.anchor_wall);
        let media_delta = Duration::from_secs_f64((wall_delta.as_secs_f64() * self.speed).max(0.0));
        let raw = self.anchor_media.saturating_add(media_delta);
        if self.meta.duration > Duration::ZERO {
            raw.min(self.meta.duration)
        } else {
            raw
        }
    }

    fn clamp_seek(&self, target_secs: f64) -> Duration {
        let clamped = target_secs.max(0.0);
        if self.meta.duration > Duration::ZERO {
            let max_seek = self
                .meta
                .duration
                .saturating_sub(self.frame_period())
                .as_secs_f64();
            Duration::from_secs_f64(clamped.min(max_seek))
        } else {
            Duration::from_secs_f64(clamped)
        }
    }

    fn request_relaunch(&mut self, seek: Duration, size: (u32, u32), now: Duration) {
        self.target_size = Some(size);
        self.position = seek;
        self.anchor_media = seek;
        self.anchor_wall = now;
        self.relaunch = Some(RelaunchReq {
            seek,
            width: size.0,
            height: size.1,
        });
        self.generation += 1;
        if self.state == PlaybackState::Paused {
            self.pending_steps = 1;
        }
        self.damaged = true;
    }
}

type ActiveChild = Arc<Mutex<Option<(u64, Child)>>>;

struct LiveVideo {
    shared: Arc<(Mutex<VideoShared>, Condvar)>,
    active_child: ActiveChild,
    clock: Arc<dyn Clock>,
    thread: Option<JoinHandle<()>>,
}

impl Drop for LiveVideo {
    fn drop(&mut self) {
        {
            let mut guard = self.shared.0.lock().unwrap_or_else(PoisonError::into_inner);
            guard.stop = true;
            guard.generation += 1;
            kill_child_before_gen(&self.active_child, guard.generation);
            self.shared.1.notify_all();
        }
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
        reap_active_child(&self.active_child);
    }
}

enum VideoBody {
    Live(LiveVideo),
    Error { message: String, damaged: bool },
}

pub struct Video {
    body: VideoBody,
    cell_size: Size,
}

impl Video {
    pub fn from_config(config: &Value, waker: Waker) -> (Self, String) {
        Self::from_config_with_bins(
            config,
            Arc::new(SystemClock::new()),
            waker,
            VideoBins::default(),
        )
    }

    pub fn from_config_with_bins(
        config: &Value,
        clock: Arc<dyn Clock>,
        waker: Waker,
        bins: VideoBins,
    ) -> (Self, String) {
        let cell_size = parsed_cell_size(config)
            .unwrap_or_else(|| Size::new(DEFAULT_CELL_WIDTH, DEFAULT_CELL_HEIGHT));
        let Some(raw_file) = config.get("file").and_then(Value::as_str) else {
            return (
                Self::error("falta la ruta del fichero de vídeo".into(), cell_size),
                "video".into(),
            );
        };
        let path = expand_home(raw_file);
        let title = path
            .file_name()
            .and_then(|n| n.to_str())
            .filter(|s| !s.is_empty())
            .unwrap_or("video")
            .to_owned();
        let meta = match probe_video(&bins.ffprobe, &path) {
            Ok(meta) => meta,
            Err(err) => return (Self::error(err, cell_size), title),
        };
        let video = Self::with_meta(path, meta, clock, cell_size, waker, bins.ffmpeg);
        (video, title)
    }

    pub fn with_meta(
        path: PathBuf,
        meta: VideoMeta,
        clock: Arc<dyn Clock>,
        cell_size: Size,
        waker: Waker,
        ffmpeg_bin: String,
    ) -> Self {
        let shared = Arc::new((
            Mutex::new(VideoShared::new(meta, clock.now())),
            Condvar::new(),
        ));
        let active_child = Arc::new(Mutex::new(None));
        let thread = spawn_reader_thread(
            path,
            ffmpeg_bin,
            shared.clone(),
            active_child.clone(),
            clock.clone(),
            waker,
        );
        Self {
            body: VideoBody::Live(LiveVideo {
                shared,
                active_child,
                clock,
                thread,
            }),
            cell_size,
        }
    }

    pub fn error(message: String, cell_size: Size) -> Self {
        Self {
            body: VideoBody::Error {
                message,
                damaged: true,
            },
            cell_size,
        }
    }

    pub fn notify_clock(&self) {
        if let VideoBody::Live(live) = &self.body {
            live.shared.1.notify_all();
        }
    }

    pub fn state(&self) -> Option<PlaybackState> {
        let VideoBody::Live(live) = &self.body else {
            return None;
        };
        Some(
            live.shared
                .0
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .state,
        )
    }

    pub fn speed(&self) -> Option<f64> {
        let VideoBody::Live(live) = &self.body else {
            return None;
        };
        Some(
            live.shared
                .0
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .speed,
        )
    }

    pub fn position(&self) -> Option<Duration> {
        let VideoBody::Live(live) = &self.body else {
            return None;
        };
        Some(
            live.shared
                .0
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .position,
        )
    }

    pub fn frames_read(&self) -> u64 {
        let VideoBody::Live(live) = &self.body else {
            return 0;
        };
        live.shared
            .0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .frames_read
    }

    pub fn frames_dropped(&self) -> u64 {
        let VideoBody::Live(live) = &self.body else {
            return 0;
        };
        live.shared
            .0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .frames_dropped
    }

    pub fn child_pid(&self) -> Option<u32> {
        let VideoBody::Live(live) = &self.body else {
            return None;
        };
        live.active_child
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
            .map(|(_, child)| child.id())
    }

    fn handle_key(&mut self, key: KeyEvent) -> Handled {
        if !key.pressed {
            return Handled::No;
        }
        let VideoBody::Live(live) = &self.body else {
            return Handled::No;
        };
        let plain = key.mods == Mods::NONE;
        let plain_or_shift = key.mods == Mods::NONE || key.mods == Mods::SHIFT;
        let action = match key.key {
            Key::Named(NamedKey::Space) if plain => {
                if key.repeat {
                    return Handled::Yes;
                }
                VideoAction::TogglePause
            }
            Key::Char('.') if plain => VideoAction::StepForward,
            Key::Char(',') if plain => VideoAction::StepBackward,
            Key::Named(NamedKey::Left) if plain => VideoAction::Seek(-SEEK_STEP_SECS),
            Key::Named(NamedKey::Right) if plain => VideoAction::Seek(SEEK_STEP_SECS),
            Key::Char('+') | Key::Char('=') if plain_or_shift => VideoAction::Faster,
            Key::Char('-') if plain_or_shift => VideoAction::Slower,
            _ => return Handled::No,
        };
        let now = live.clock.now();
        let mut need_kill = false;
        {
            let mut guard = live.shared.0.lock().unwrap_or_else(PoisonError::into_inner);
            if guard.error.is_some() {
                return Handled::Yes;
            }
            match action {
                VideoAction::TogglePause => match guard.state {
                    PlaybackState::Playing => {
                        guard.position = guard.media_now(now);
                        guard.anchor_media = guard.position;
                        guard.anchor_wall = now;
                        guard.state = PlaybackState::Paused;
                        guard.pending_steps = 0;
                        guard.damaged = true;
                    }
                    PlaybackState::Paused => {
                        guard.anchor_media = guard.position;
                        guard.anchor_wall = now;
                        guard.state = PlaybackState::Playing;
                        guard.damaged = true;
                    }
                    PlaybackState::Ended => {
                        guard.state = PlaybackState::Playing;
                        if let Some(size) = guard.target_size {
                            guard.request_relaunch(Duration::ZERO, size, now);
                            need_kill = true;
                        }
                    }
                },
                VideoAction::StepForward => {
                    if guard.state == PlaybackState::Paused {
                        guard.pending_steps = guard.pending_steps.saturating_add(1);
                    }
                }
                VideoAction::StepBackward => {
                    let step = guard.frame_period().as_secs_f64();
                    let cur = if guard.state == PlaybackState::Ended {
                        guard.meta.duration.as_secs_f64()
                    } else {
                        guard.media_now(now).as_secs_f64()
                    };
                    let target = guard.clamp_seek(cur - step);
                    if guard.state == PlaybackState::Ended {
                        guard.state = PlaybackState::Paused;
                    }
                    if let Some(size) = guard.target_size {
                        guard.request_relaunch(target, size, now);
                        need_kill = true;
                    }
                }
                VideoAction::Seek(delta) => {
                    let cur = if guard.state == PlaybackState::Ended {
                        guard.meta.duration.as_secs_f64()
                    } else {
                        guard.media_now(now).as_secs_f64()
                    };
                    let target = guard.clamp_seek(cur + delta);
                    if guard.state == PlaybackState::Ended && delta < 0.0 {
                        guard.state = PlaybackState::Playing;
                    }
                    if let Some(size) = guard.target_size {
                        guard.request_relaunch(target, size, now);
                        need_kill = true;
                    }
                }
                VideoAction::Faster => {
                    let next = (guard.speed * 2.0).clamp(MIN_SPEED, MAX_SPEED);
                    if (next - guard.speed).abs() > f64::EPSILON {
                        let cur = guard.media_now(now);
                        guard.position = cur;
                        guard.anchor_media = cur;
                        guard.anchor_wall = now;
                        guard.speed = next;
                        guard.damaged = true;
                    }
                }
                VideoAction::Slower => {
                    let next = (guard.speed * 0.5).clamp(MIN_SPEED, MAX_SPEED);
                    if (next - guard.speed).abs() > f64::EPSILON {
                        let cur = guard.media_now(now);
                        guard.position = cur;
                        guard.anchor_media = cur;
                        guard.anchor_wall = now;
                        guard.speed = next;
                        guard.damaged = true;
                    }
                }
            }
            if need_kill {
                kill_child_before_gen(&live.active_child, guard.generation);
            }
            live.shared.1.notify_all();
        }
        Handled::Yes
    }
}

enum VideoAction {
    TogglePause,
    StepForward,
    StepBackward,
    Seek(f64),
    Faster,
    Slower,
}

impl Component for Video {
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
                        VideoBody::Live(live) => {
                            live.shared
                                .0
                                .lock()
                                .unwrap_or_else(PoisonError::into_inner)
                                .damaged = true;
                        }
                        VideoBody::Error { damaged, .. } => *damaged = true,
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
            VideoBody::Error { message, damaged } => {
                draw_error_panel(
                    scene,
                    area,
                    theme,
                    metrics,
                    "No se pudo abrir el vídeo",
                    message,
                );
                *damaged = false;
            }
            VideoBody::Live(live) => {
                let now = live.clock.now();
                let (frame, error, state, speed, position, duration) = {
                    let mut guard = live.shared.0.lock().unwrap_or_else(PoisonError::into_inner);
                    if guard.error.is_none() && area.w >= 2.0 && area.h >= 2.0 {
                        let desired = fit_size(
                            guard.meta.width,
                            guard.meta.height,
                            area.w.floor() as u32,
                            area.h.floor() as u32,
                        );
                        if guard.target_size != Some(desired) {
                            if guard.state == PlaybackState::Ended {
                                guard.target_size = Some(desired);
                            } else {
                                let seek = if guard.target_size.is_none() {
                                    guard.position
                                } else {
                                    guard.media_now(now)
                                };
                                guard.request_relaunch(seek, desired, now);
                                kill_child_before_gen(&live.active_child, guard.generation);
                                live.shared.1.notify_all();
                            }
                        }
                    }
                    guard.damaged = false;
                    (
                        guard.current_frame.clone(),
                        guard.error.clone(),
                        guard.state,
                        guard.speed,
                        guard.position,
                        guard.meta.duration,
                    )
                };
                if let Some(msg) = error {
                    draw_error_panel(
                        scene,
                        area,
                        theme,
                        metrics,
                        "No se pudo reproducir el vídeo",
                        &msg,
                    );
                    return;
                }
                let badge = status_label(state, speed, position, duration);
                scene.clipped(area, |scene| {
                    scene.rect(area, theme.color("terminal.background"));
                    if let Some(image) = frame {
                        let (dw, dh) = fit_size(
                            image.width,
                            image.height,
                            area.w.floor().max(2.0) as u32,
                            area.h.floor().max(2.0) as u32,
                        );
                        let x = area.x + ((area.w - dw as f32) * 0.5).max(0.0);
                        let y = area.y + ((area.h - dh as f32) * 0.5).max(0.0);
                        scene.push(Prim::Image {
                            rect: Rect::new(x, y, dw as f32, dh as f32),
                            image,
                            opacity: 1.0,
                        });
                    }
                    if let Some(label) = badge.as_deref() {
                        draw_status_badge(scene, area, theme, metrics, label);
                    }
                });
            }
        }
    }

    fn damaged(&self) -> bool {
        match &self.body {
            VideoBody::Error { damaged, .. } => *damaged,
            VideoBody::Live(live) => {
                live.shared
                    .0
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .damaged
            }
        }
    }
}

enum ReadPlan {
    StepOne,
    SkipAndKeep { skip: u64 },
}

fn spawn_reader_thread(
    path: PathBuf,
    ffmpeg_bin: String,
    shared: Arc<(Mutex<VideoShared>, Condvar)>,
    active_child: ActiveChild,
    clock: Arc<dyn Clock>,
    waker: Waker,
) -> Option<JoinHandle<()>> {
    thread::Builder::new()
        .name("video-ffmpeg".into())
        .spawn(move || {
            let mut stdout: Option<ChildStdout> = None;
            let mut stream_width = 0u32;
            let mut stream_height = 0u32;
            let mut stream_start = Duration::ZERO;
            let mut stream_idx = 0u64;
            let mut scratch = Vec::<u8>::new();

            loop {
                let (plan, my_gen, fps) = {
                    let mut guard = shared.0.lock().unwrap_or_else(PoisonError::into_inner);
                    if guard.stop {
                        break;
                    }
                    if let Some(req) = guard.relaunch.take() {
                        let fps = guard.meta.fps;
                        let spawn_gen = guard.generation;
                        drop(guard);
                        stdout = None;
                        reap_active_child(&active_child);
                        match spawn_ffmpeg(&ffmpeg_bin, &path, req, fps) {
                            Ok((child, out)) => {
                                let stale_child = {
                                    let guard =
                                        shared.0.lock().unwrap_or_else(PoisonError::into_inner);
                                    if guard.stop || guard.generation != spawn_gen {
                                        Some(child)
                                    } else {
                                        *active_child
                                            .lock()
                                            .unwrap_or_else(PoisonError::into_inner) =
                                            Some((spawn_gen, child));
                                        None
                                    }
                                };
                                if let Some(mut child) = stale_child {
                                    drop(out);
                                    let _ = child.kill();
                                    let _ = child.wait();
                                    continue;
                                }
                                stdout = Some(out);
                                stream_width = req.width;
                                stream_height = req.height;
                                stream_start = req.seek;
                                stream_idx = 0;
                                scratch.resize((req.width as usize) * (req.height as usize) * 4, 0);
                            }
                            Err(err) => {
                                let mut guard =
                                    shared.0.lock().unwrap_or_else(PoisonError::into_inner);
                                guard.error = Some(err);
                                guard.state = PlaybackState::Ended;
                                guard.damaged = true;
                                drop(guard);
                                waker.wake();
                            }
                        }
                        continue;
                    }

                    if stdout.is_none() || guard.error.is_some() {
                        drop(shared.1.wait(guard));
                        continue;
                    }

                    match guard.state {
                        PlaybackState::Ended => {
                            drop(shared.1.wait(guard));
                            continue;
                        }
                        PlaybackState::Paused => {
                            if guard.pending_steps == 0 {
                                drop(shared.1.wait(guard));
                                continue;
                            }
                            guard.pending_steps -= 1;
                            (ReadPlan::StepOne, guard.generation, guard.meta.fps)
                        }
                        PlaybackState::Playing => {
                            let fps = guard.meta.fps.max(1.0);
                            if stream_idx == 0 {
                                (ReadPlan::SkipAndKeep { skip: 0 }, guard.generation, fps)
                            } else {
                                let stride = if guard.speed > 1.0 {
                                    guard.speed.round().max(1.0) as u64
                                } else {
                                    1
                                };
                                let desired_idx = stream_idx + stride - 1;
                                let desired_media = stream_start.saturating_add(
                                    Duration::from_secs_f64(desired_idx as f64 / fps),
                                );
                                let now = clock.now();
                                let media_now = guard.media_now(now);
                                if desired_media > media_now {
                                    let media_rem = desired_media.saturating_sub(media_now);
                                    let wait = Duration::from_secs_f64(
                                        (media_rem.as_secs_f64() / guard.speed).max(0.0),
                                    )
                                    .max(MIN_WAIT);
                                    drop(shared.1.wait_timeout(guard, wait));
                                    continue;
                                }
                                let elapsed_stream =
                                    media_now.saturating_sub(stream_start).as_secs_f64();
                                let clock_idx = (elapsed_stream * fps).floor().max(0.0) as u64;
                                let target_idx = desired_idx.max(clock_idx);
                                let skip = target_idx.saturating_sub(stream_idx);
                                (ReadPlan::SkipAndKeep { skip }, guard.generation, fps)
                            }
                        }
                    }
                };

                let Some(reader) = stdout.as_mut() else {
                    continue;
                };
                let frame_bytes = (stream_width as usize) * (stream_height as usize) * 4;
                if scratch.len() != frame_bytes {
                    scratch.resize(frame_bytes, 0);
                }

                let (kept_frame, read_count, dropped_count, hit_eof): (
                    Option<Arc<[u8]>>,
                    u64,
                    u64,
                    bool,
                ) = match plan {
                    ReadPlan::StepOne => match reader.read_exact(&mut scratch) {
                        Ok(()) => (Some(Arc::from(scratch.as_slice())), 1, 0, false),
                        Err(_) => (None, 0, 0, true),
                    },
                    ReadPlan::SkipAndKeep { skip } => {
                        let mut reads = 0u64;
                        let mut eof = false;
                        for _ in 0..=skip {
                            match reader.read_exact(&mut scratch) {
                                Ok(()) => {
                                    reads += 1;
                                }
                                Err(_) => {
                                    eof = true;
                                    break;
                                }
                            }
                        }
                        let last_ok = (reads > 0).then(|| Arc::from(scratch.as_slice()));
                        let dropped = reads.saturating_sub(1);
                        (last_ok, reads, dropped, eof)
                    }
                };

                let first_frame_of_stream = stream_idx == 0;
                stream_idx = stream_idx.saturating_add(read_count);

                let should_wake = {
                    let mut guard = shared.0.lock().unwrap_or_else(PoisonError::into_inner);
                    if guard.stop {
                        break;
                    }
                    if guard.generation != my_gen {
                        continue;
                    }
                    let mut changed = false;
                    if let Some(rgba) = kept_frame
                        && let Some(img) = Image::new(stream_width, stream_height, rgba)
                    {
                        let frame_index = stream_idx.saturating_sub(1);
                        let pos = stream_start.saturating_add(Duration::from_secs_f64(
                            frame_index as f64 / fps.max(1.0),
                        ));
                        let pos = if guard.meta.duration > Duration::ZERO {
                            pos.min(guard.meta.duration)
                        } else {
                            pos
                        };
                        guard.current_frame = Some(img);
                        guard.position = pos;
                        if first_frame_of_stream {
                            guard.anchor_media = pos;
                            guard.anchor_wall = clock.now();
                        }
                        guard.frames_read = guard.frames_read.saturating_add(read_count);
                        guard.frames_dropped = guard.frames_dropped.saturating_add(dropped_count);
                        guard.damaged = true;
                        changed = true;
                    }
                    if hit_eof {
                        guard.state = PlaybackState::Ended;
                        if guard.meta.duration > Duration::ZERO {
                            guard.position = guard.meta.duration;
                        }
                        guard.damaged = true;
                        changed = true;
                    }
                    changed
                };

                if hit_eof {
                    stdout = None;
                    reap_active_child(&active_child);
                }
                if should_wake {
                    waker.wake();
                }
            }

            drop(stdout);
            reap_active_child(&active_child);
        })
        .ok()
}

fn spawn_ffmpeg(
    ffmpeg_bin: &str,
    path: &Path,
    req: RelaunchReq,
    fps: f64,
) -> Result<(Child, ChildStdout), String> {
    let ss = format!("{:.6}", req.seek.as_secs_f64());
    let vf = format!("scale={}:{},fps={:.6}", req.width, req.height, fps.max(1.0));
    let mut child = ProcessCommand::new(ffmpeg_bin)
        .args(["-v", "error", "-nostdin", "-ss", &ss, "-i"])
        .arg(path)
        .args(["-vf", &vf, "-f", "rawvideo", "-pix_fmt", "rgba", "-"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| {
            if e.kind() == ErrorKind::NotFound {
                format!("falta {ffmpeg_bin} en PATH (instala ffmpeg)")
            } else {
                format!("no se pudo ejecutar {ffmpeg_bin}: {e}")
            }
        })?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| "ffmpeg no abrió tubería de salida".to_owned())?;
    Ok((child, stdout))
}

fn kill_child_before_gen(slot: &ActiveChild, generation: u64) {
    let mut guard = slot.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some((child_gen, child)) = guard.as_mut()
        && *child_gen < generation
    {
        let _ = child.kill();
    }
}

fn reap_active_child(slot: &ActiveChild) {
    let child = slot.lock().unwrap_or_else(PoisonError::into_inner).take();
    if let Some((_, mut child)) = child {
        let _ = child.kill();
        let _ = child.wait();
    }
}
