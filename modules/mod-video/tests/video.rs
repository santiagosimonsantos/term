use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command as ProcessCommand, Stdio};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use mod_video::VideoModule;
use mod_video::player::{ManualClock, PlaybackState};
use mod_video::video::{Video, VideoBins, VideoMeta, fit_size, parse_ffprobe_json};
use serde_json::json;
use term_core::{
    Color, Command, Component, Ctx, Effect, Event, Handled, Image, Key, KeyEvent, Mods, Module,
    NamedKey, Prim, Rect, Registry, Scene, Size, SlotId, Theme, ThemeValue, Waker,
};

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        let n = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir =
            std::env::temp_dir().join(format!("term-mod-video-{tag}-{}-{n}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn has_ffmpeg() -> bool {
    let ok = |bin: &str| {
        ProcessCommand::new(bin)
            .arg("-version")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
    };
    ok("ffmpeg") && ok("ffprobe")
}

fn generate_test_video(
    dir: &Path,
    name: &str,
    duration_secs: u32,
    w: u32,
    h: u32,
    fps: u32,
) -> PathBuf {
    let out = dir.join(name);
    let src = format!("testsrc=duration={duration_secs}:size={w}x{h}:rate={fps}");
    let status = ProcessCommand::new("ffmpeg")
        .args([
            "-v",
            "error",
            "-y",
            "-f",
            "lavfi",
            "-i",
            &src,
            "-c:v",
            "libvpx",
            "-deadline",
            "realtime",
            "-cpu-used",
            "8",
            "-b:v",
            "200k",
        ])
        .arg(&out)
        .stdin(Stdio::null())
        .status()
        .expect("spawn ffmpeg for test fixture");
    assert!(status.success(), "ffmpeg failed generating synthetic video");
    out
}

fn test_theme() -> Theme {
    let mut reg = Registry::default();
    let mut module = VideoModule::default();
    module.register(&mut reg.for_module(0, "video"));

    let mut values = HashMap::new();
    let base = [
        ("terminal.foreground", Color::rgb8(214, 214, 214)),
        ("terminal.background", Color::rgb8(13, 13, 15)),
        ("terminal.cursor", Color::rgb8(245, 169, 127)),
        ("ui.fg", Color::rgb8(214, 214, 214)),
        ("ui.muted", Color::rgb8(122, 127, 138)),
        ("ui.surface", Color::rgb8(22, 22, 26)),
        ("ui.border.idle", Color::rgb8(38, 38, 43)),
    ];
    for (k, c) in base {
        values.insert(k.to_owned(), ThemeValue::Color(c));
    }
    for i in 0..8 {
        values.insert(
            format!("terminal.ansi.{i}"),
            ThemeValue::Color(Color::rgb8((i * 30 + 20) as u8, 120, 180)),
        );
        values.insert(
            format!("terminal.bright.{i}"),
            ThemeValue::Color(Color::rgb8((i * 30 + 40) as u8, 180, 220)),
        );
    }
    let theme = Theme::new(values, &reg.tokens);
    assert!(theme.missing(&reg.tokens).is_empty());
    theme
}

fn key_ev(key: Key, mods: Mods) -> Event {
    Event::Key(KeyEvent {
        key,
        mods,
        pressed: true,
        repeat: false,
    })
}

fn noop_cx() -> Ctx {
    Ctx::new(Some(SlotId(1)), true, Waker::new(|| {}))
}

fn scene_images(scene: &Scene) -> Vec<Image> {
    scene
        .prims
        .iter()
        .filter_map(|p| match p {
            Prim::Image { image, .. } => Some(image.clone()),
            _ => None,
        })
        .collect()
}

fn scene_texts(scene: &Scene) -> Vec<String> {
    scene
        .prims
        .iter()
        .filter_map(|p| match p {
            Prim::Text { text, .. } => Some(text.clone()),
            _ => None,
        })
        .collect()
}

fn wait_frame(video: &mut Video, rx: &Receiver<()>, area: Rect, theme: &Theme) -> Option<Image> {
    rx.recv_timeout(Duration::from_secs(5))
        .expect("timed out waiting for video frame wake");
    while rx.try_recv().is_ok() {}
    let mut scene = Scene::default();
    video.draw(area, &mut scene, theme);
    scene_images(&scene).into_iter().last()
}

#[test]
fn parse_ffprobe_json_and_fit_size_preserve_aspect_ratio() {
    let raw = br#"{
        "streams": [{ "width": 1920, "height": 1080, "r_frame_rate": "30000/1001", "avg_frame_rate": "24/1" }],
        "format": { "duration": "12.500000" }
    }"#;
    let meta = parse_ffprobe_json(raw).unwrap();
    assert_eq!(meta.width, 1920);
    assert_eq!(meta.height, 1080);
    assert!((meta.fps - 24.0).abs() < 1e-6);
    assert_eq!(meta.duration, Duration::from_millis(12500));

    assert!(parse_ffprobe_json(br#"{"streams": []}"#).is_err());
    assert_eq!(fit_size(160, 120, 320, 120), (160, 120));
    assert_eq!(fit_size(160, 120, 80, 100), (80, 60));
    assert_eq!(fit_size(1920, 1080, 640, 480), (640, 360));
}

#[test]
fn video_open_respects_enabled_flag_and_supports_overlay() {
    let mut module = VideoModule::default();
    let mut reg = Registry::default();
    module.register(&mut reg.for_module(0, "video"));
    assert_eq!(reg.component_owner("video"), Some(0));
    assert_eq!(reg.command_owner("video.open"), Some(0));

    let mut cx = noop_cx();
    module.start(&json!({}), &mut cx);
    assert!(
        module
            .command(
                &Command::new("video.open", vec!["clip.webm".into()]),
                &mut cx
            )
            .is_err()
    );
    assert!(
        module
            .create("video", &json!({"file": "clip.webm"}), &mut cx)
            .is_none()
    );

    module.start(&json!({"enabled": true}), &mut cx);
    assert!(
        module
            .command(&Command::new("video.open", vec![]), &mut cx)
            .is_err()
    );
    assert!(
        module
            .command(
                &Command::new("video.open", vec!["--overlay".into()]),
                &mut cx
            )
            .is_err()
    );

    module
        .command(
            &Command::new("video.open", vec!["/tmp/a.webm".into()]),
            &mut cx,
        )
        .unwrap();
    assert_eq!(
        cx.take_effects(),
        vec![Effect::Run(Command::new(
            "tab.new",
            vec!["video".into(), "{\"file\":\"/tmp/a.webm\"}".into()],
        ))]
    );

    module
        .command(
            &Command::new(
                "video.open",
                vec!["--overlay".into(), "/nonexistent/overlay.webm".into()],
            ),
            &mut cx,
        )
        .unwrap();
    assert_eq!(
        cx.take_effects(),
        vec![Effect::Run(Command::new(
            "layout.overlay",
            vec!["video".into()],
        ))]
    );

    let comp = module
        .create("video", &json!({}), &mut cx)
        .expect("overlay create should build video component");
    assert!(comp.damaged());
    let title_published = cx.take_effects().into_iter().any(|e| {
        matches!(e, Effect::Publish(ev) if ev.name == "pane.title" && ev.payload["title"] == "overlay.webm")
    });
    assert!(title_published);
}

#[test]
fn missing_binaries_and_unreadable_file_show_error_panel() {
    let theme = test_theme();
    let area = Rect::new(0.0, 0.0, 500.0, 240.0);

    let (mut missing_file, _) = Video::from_config_with_bins(
        &json!({"file": "/definitely/not/a/real/video.webm"}),
        Arc::new(ManualClock::new(Duration::ZERO)),
        Waker::new(|| {}),
        VideoBins::default(),
    );
    let mut scene = Scene::default();
    missing_file.draw(area, &mut scene, &theme);
    assert!(!missing_file.damaged());
    assert!(
        scene_texts(&scene)
            .iter()
            .any(|t| t.contains("No se pudo abrir"))
    );

    let dir = TempDir::new("missing-bin");
    let dummy = dir.path().join("clip.webm");
    fs::write(&dummy, b"not a real video").unwrap();
    let (mut missing_probe, _) = Video::from_config_with_bins(
        &json!({"file": dummy.to_string_lossy()}),
        Arc::new(ManualClock::new(Duration::ZERO)),
        Waker::new(|| {}),
        VideoBins {
            ffmpeg: "nonexistent-ffmpeg-bin-xyz".into(),
            ffprobe: "nonexistent-ffprobe-bin-xyz".into(),
        },
    );
    scene.clear();
    missing_probe.draw(area, &mut scene, &theme);
    assert!(!missing_probe.damaged());
    assert!(
        scene_texts(&scene)
            .iter()
            .any(|t| t.contains("nonexistent-ffprobe-bin-xyz"))
    );

    let (tx, rx) = mpsc::channel();
    let mut missing_ffmpeg = Video::with_meta(
        dummy,
        VideoMeta {
            width: 64,
            height: 48,
            fps: 10.0,
            duration: Duration::from_secs(1),
        },
        Arc::new(ManualClock::new(Duration::ZERO)),
        Size::new(8.0, 16.0),
        Waker::new(move || {
            let _ = tx.send(());
        }),
        "nonexistent-ffmpeg-bin-xyz".into(),
    );
    scene.clear();
    missing_ffmpeg.draw(area, &mut scene, &theme);
    rx.recv_timeout(Duration::from_secs(3))
        .expect("missing ffmpeg should wake with error");
    scene.clear();
    missing_ffmpeg.draw(area, &mut scene, &theme);
    assert!(!missing_ffmpeg.damaged());
    assert!(
        scene_texts(&scene)
            .iter()
            .any(|t| t.contains("nonexistent-ffmpeg-bin-xyz"))
    );
}

#[test]
fn synthetic_video_decodes_frames_with_aspect_scale_and_resizes() {
    if !has_ffmpeg() {
        eprintln!("AVISO: se omite test de vídeo porque falta ffmpeg/ffprobe");
        return;
    }
    let dir = TempDir::new("frames");
    let path = generate_test_video(dir.path(), "sample.webm", 1, 160, 120, 10);
    let theme = test_theme();
    let clock = Arc::new(ManualClock::new(Duration::ZERO));
    let (tx, rx) = mpsc::channel();
    let waker = Waker::new(move || {
        let _ = tx.send(());
    });
    let (mut video, title) = Video::from_config_with_bins(
        &json!({"file": path.to_string_lossy()}),
        clock.clone(),
        waker,
        VideoBins::default(),
    );
    assert_eq!(title, "sample.webm");

    let area = Rect::new(0.0, 0.0, 320.0, 120.0);
    let mut scene = Scene::default();
    video.draw(area, &mut scene, &theme);

    let mut seen_ids = Vec::new();
    let first = wait_frame(&mut video, &rx, area, &theme).expect("first frame");
    assert_eq!((first.width, first.height), (160, 120));
    assert_eq!(first.rgba.len(), 160 * 120 * 4);
    seen_ids.push(first.id);

    for _ in 0..12 {
        if video.state() == Some(PlaybackState::Ended) {
            break;
        }
        clock.advance(Duration::from_millis(100));
        video.notify_clock();
        if let Some(img) = wait_frame(&mut video, &rx, area, &theme) {
            assert_eq!((img.width, img.height), (160, 120));
            if seen_ids.last() != Some(&img.id) {
                seen_ids.push(img.id);
            }
        }
    }
    assert_eq!(video.state(), Some(PlaybackState::Ended));
    assert!(
        seen_ids.len() >= 8,
        "expected ~10 frames, got {}",
        seen_ids.len()
    );

    let mut cx = noop_cx();
    video.on_event(&key_ev(Key::Named(NamedKey::Space), Mods::NONE), &mut cx);
    let small_area = Rect::new(0.0, 0.0, 80.0, 100.0);
    scene.clear();
    video.draw(small_area, &mut scene, &theme);

    let mut resized = None;
    for _ in 0..5 {
        if let Some(img) = wait_frame(&mut video, &rx, small_area, &theme)
            && (img.width, img.height) == (80, 60)
        {
            resized = Some(img);
            break;
        }
    }
    let resized = resized.expect("resize should relaunch ffmpeg with 80x60");
    assert_eq!(resized.rgba.len(), 80 * 60 * 4);
}

#[test]
fn synthetic_video_pause_stops_pipe_reads_and_steps_forward_and_back() {
    if !has_ffmpeg() {
        eprintln!("AVISO: se omite test de pausa porque falta ffmpeg/ffprobe");
        return;
    }
    let dir = TempDir::new("pause");
    let path = generate_test_video(dir.path(), "pause.webm", 3, 64, 48, 10);
    let theme = test_theme();
    let clock = Arc::new(ManualClock::new(Duration::ZERO));
    let (tx, rx) = mpsc::channel();
    let (mut video, _) = Video::from_config_with_bins(
        &json!({"file": path.to_string_lossy()}),
        clock.clone(),
        Waker::new(move || {
            let _ = tx.send(());
        }),
        VideoBins::default(),
    );
    let area = Rect::new(0.0, 0.0, 320.0, 240.0);
    let mut scene = Scene::default();
    video.draw(area, &mut scene, &theme);
    let f0 = wait_frame(&mut video, &rx, area, &theme).expect("frame 0");

    let mut cx = noop_cx();
    assert_eq!(
        video.on_event(&key_ev(Key::Named(NamedKey::Space), Mods::NONE), &mut cx),
        Handled::Yes
    );
    assert_eq!(video.state(), Some(PlaybackState::Paused));
    scene.clear();
    video.draw(area, &mut scene, &theme);
    assert!(!video.damaged());
    assert!(scene_texts(&scene).iter().any(|t| t.contains("Pausa")));

    while rx.try_recv().is_ok() {}
    let reads_paused = video.frames_read();
    clock.advance(Duration::from_secs(2));
    video.notify_clock();
    assert!(rx.recv_timeout(Duration::from_millis(150)).is_err());
    assert_eq!(video.frames_read(), reads_paused);
    assert!(!video.damaged());

    assert_eq!(
        video.on_event(&key_ev(Key::Char('.'), Mods::NONE), &mut cx),
        Handled::Yes
    );
    let f1 = wait_frame(&mut video, &rx, area, &theme).expect("stepped forward 1");
    assert_ne!(f1.id, f0.id);
    assert_eq!(video.frames_read(), reads_paused + 1);
    assert_eq!(video.state(), Some(PlaybackState::Paused));

    video.on_event(&key_ev(Key::Char('.'), Mods::NONE), &mut cx);
    let f2 = wait_frame(&mut video, &rx, area, &theme).expect("stepped forward 2");
    assert_ne!(f2.id, f1.id);
    let pos_after_two_steps = video.position().unwrap();
    assert!(pos_after_two_steps >= Duration::from_millis(150));

    assert_eq!(
        video.on_event(&key_ev(Key::Char(','), Mods::NONE), &mut cx),
        Handled::Yes
    );
    let f_back = wait_frame(&mut video, &rx, area, &theme).expect("stepped back");
    assert_ne!(f_back.id, f2.id);
    assert_eq!(video.state(), Some(PlaybackState::Paused));
    assert!(video.position().unwrap() < pos_after_two_steps);
}

#[test]
fn synthetic_video_seeks_and_drops_frames_above_1x() {
    if !has_ffmpeg() {
        eprintln!("AVISO: se omite test de salto/velocidad porque falta ffmpeg/ffprobe");
        return;
    }
    let dir = TempDir::new("seek-speed");
    let path = generate_test_video(dir.path(), "long.webm", 7, 64, 48, 10);
    let theme = test_theme();
    let clock = Arc::new(ManualClock::new(Duration::ZERO));
    let (tx, rx) = mpsc::channel();
    let (mut video, _) = Video::from_config_with_bins(
        &json!({"file": path.to_string_lossy()}),
        clock.clone(),
        Waker::new(move || {
            let _ = tx.send(());
        }),
        VideoBins::default(),
    );
    let area = Rect::new(0.0, 0.0, 64.0, 48.0);
    let mut scene = Scene::default();
    video.draw(area, &mut scene, &theme);
    wait_frame(&mut video, &rx, area, &theme).expect("initial frame");

    let mut cx = noop_cx();
    assert_eq!(
        video.on_event(&key_ev(Key::Named(NamedKey::Right), Mods::NONE), &mut cx),
        Handled::Yes
    );
    wait_frame(&mut video, &rx, area, &theme).expect("frame after +5s seek");
    assert!(
        video.position().unwrap() >= Duration::from_secs(4),
        "expected position around 5s, got {:?}",
        video.position()
    );

    assert_eq!(
        video.on_event(&key_ev(Key::Named(NamedKey::Left), Mods::NONE), &mut cx),
        Handled::Yes
    );
    wait_frame(&mut video, &rx, area, &theme).expect("frame after -5s seek");
    assert!(
        video.position().unwrap() <= Duration::from_millis(500),
        "expected position near 0s, got {:?}",
        video.position()
    );

    assert_eq!(video.speed(), Some(1.0));
    video.on_event(&key_ev(Key::Char('+'), Mods::SHIFT), &mut cx);
    assert_eq!(video.speed(), Some(2.0));
    clock.advance(Duration::from_millis(100));
    video.notify_clock();
    wait_frame(&mut video, &rx, area, &theme).expect("2x frame");
    assert!(
        video.frames_dropped() >= 1,
        "expected dropped frames at 2x, got {}",
        video.frames_dropped()
    );

    video.on_event(&key_ev(Key::Char('+'), Mods::NONE), &mut cx);
    video.on_event(&key_ev(Key::Char('+'), Mods::NONE), &mut cx);
    assert_eq!(video.speed(), Some(4.0));

    for _ in 0..5 {
        video.on_event(&key_ev(Key::Char('-'), Mods::NONE), &mut cx);
    }
    assert_eq!(video.speed(), Some(0.25));
    assert_eq!(
        video.on_event(&key_ev(Key::Char('+'), Mods::CTRL), &mut cx),
        Handled::No
    );
}

#[test]
fn dropping_video_kills_and_reaps_ffmpeg_process() {
    if !has_ffmpeg() {
        eprintln!("AVISO: se omite test de proceso hijo porque falta ffmpeg/ffprobe");
        return;
    }
    let dir = TempDir::new("drop-child");
    let path = generate_test_video(dir.path(), "long.webm", 15, 64, 48, 10);
    let theme = test_theme();
    let clock = Arc::new(ManualClock::new(Duration::ZERO));
    let (tx, rx) = mpsc::channel();
    let (mut video, _) = Video::from_config_with_bins(
        &json!({"file": path.to_string_lossy()}),
        clock,
        Waker::new(move || {
            let _ = tx.send(());
        }),
        VideoBins::default(),
    );
    let area = Rect::new(0.0, 0.0, 64.0, 48.0);
    let mut scene = Scene::default();
    video.draw(area, &mut scene, &theme);
    wait_frame(&mut video, &rx, area, &theme).expect("frame 0");

    let mut cx = noop_cx();
    video.on_event(&key_ev(Key::Named(NamedKey::Space), Mods::NONE), &mut cx);
    let pid = video.child_pid().expect("ffmpeg child should be alive");

    let alive_before = ProcessCommand::new("kill")
        .args(["-0", &pid.to_string()])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success());
    assert!(
        alive_before,
        "expected ffmpeg pid {pid} to be alive before drop"
    );

    drop(video);

    let alive_after = ProcessCommand::new("kill")
        .args(["-0", &pid.to_string()])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success());
    assert!(!alive_after, "ffmpeg pid {pid} stayed alive after drop");
}

#[test]
fn pending_overlay_overwrites_stale_and_empty_create_shows_error_panel() {
    let theme = test_theme();
    let area = Rect::new(0.0, 0.0, 480.0, 200.0);
    let mut module = VideoModule::default();
    let mut cx = noop_cx();
    module.start(&json!({"enabled": true}), &mut cx);

    module
        .command(
            &Command::new(
                "video.open",
                vec!["--overlay".into(), "/nonexistent/first.webm".into()],
            ),
            &mut cx,
        )
        .unwrap();
    module
        .command(
            &Command::new(
                "video.open",
                vec!["--overlay".into(), "/nonexistent/second.webm".into()],
            ),
            &mut cx,
        )
        .unwrap();
    let _ = cx.take_effects();

    let comp = module
        .create("video", &json!({}), &mut cx)
        .expect("create should consume latest pending overlay file");
    assert!(comp.damaged());
    let titles: Vec<String> = cx
        .take_effects()
        .into_iter()
        .filter_map(|e| match e {
            Effect::Publish(ev) if ev.name == "pane.title" => {
                ev.payload["title"].as_str().map(str::to_owned)
            }
            _ => None,
        })
        .collect();
    assert_eq!(titles, vec!["second.webm"]);

    let mut empty = module
        .create("video", &json!({}), &mut cx)
        .expect("create without file should show error panel");
    let mut scene = Scene::default();
    empty.draw(area, &mut scene, &theme);
    assert!(!empty.damaged());
    assert!(
        scene_texts(&scene)
            .iter()
            .any(|t| t.contains("falta la ruta"))
    );

    module
        .command(
            &Command::new(
                "video.open",
                vec!["--overlay".into(), "/nonexistent/stale.webm".into()],
            ),
            &mut cx,
        )
        .unwrap();
    module
        .command(
            &Command::new("video.open", vec!["/nonexistent/tab.webm".into()]),
            &mut cx,
        )
        .unwrap();
    let _ = cx.take_effects();

    let mut after_tab = module
        .create("video", &json!({}), &mut cx)
        .expect("stale pending overlay should have been cleared");
    scene.clear();
    after_tab.draw(area, &mut scene, &theme);
    assert!(
        scene_texts(&scene)
            .iter()
            .any(|t| t.contains("falta la ruta"))
    );
}

#[test]
fn rapid_relaunch_seeks_and_resizes_never_kill_new_ffmpeg() {
    if !has_ffmpeg() {
        eprintln!("AVISO: se omite test de relanzado rápido porque falta ffmpeg/ffprobe");
        return;
    }
    let dir = TempDir::new("rapid-relaunch");
    let path = generate_test_video(dir.path(), "rapid.webm", 8, 160, 120, 10);
    let theme = test_theme();
    let clock = Arc::new(ManualClock::new(Duration::ZERO));
    let (tx, rx) = mpsc::channel();
    let (mut video, _) = Video::from_config_with_bins(
        &json!({"file": path.to_string_lossy()}),
        clock.clone(),
        Waker::new(move || {
            let _ = tx.send(());
        }),
        VideoBins::default(),
    );
    let mut scene = Scene::default();
    let mut cx = noop_cx();

    let a1 = Rect::new(0.0, 0.0, 160.0, 120.0);
    let a2 = Rect::new(0.0, 0.0, 80.0, 60.0);
    let a3 = Rect::new(0.0, 0.0, 128.0, 96.0);
    video.draw(a1, &mut scene, &theme);
    wait_frame(&mut video, &rx, a1, &theme).expect("initial frame");

    for _ in 0..4 {
        video.on_event(&key_ev(Key::Named(NamedKey::Right), Mods::NONE), &mut cx);
        video.draw(a2, &mut scene, &theme);
        video.on_event(&key_ev(Key::Named(NamedKey::Left), Mods::NONE), &mut cx);
        video.draw(a3, &mut scene, &theme);
    }

    let mut final_img = None;
    for _ in 0..10 {
        if let Some(img) = wait_frame(&mut video, &rx, a3, &theme)
            && (img.width, img.height) == (128, 96)
        {
            final_img = Some(img);
            break;
        }
    }
    let final_img = final_img.expect("final 128x96 frame should arrive after rapid relaunches");
    assert_eq!(
        video.state(),
        Some(PlaybackState::Playing),
        "new ffmpeg should not be killed into Ended"
    );

    clock.advance(Duration::from_millis(100));
    video.notify_clock();
    let next_img = wait_frame(&mut video, &rx, a3, &theme).expect("next frame after relaunch");
    assert_ne!(next_img.id, final_img.id);
    assert_eq!((next_img.width, next_img.height), (128, 96));
    assert_eq!(video.state(), Some(PlaybackState::Playing));
}
