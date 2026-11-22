use std::fs;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use term_config::{load, watch};
use term_core::Waker;

fn main() {
    let dir = std::env::temp_dir().join(format!("term-config-bench-{}", std::process::id()));
    fs::create_dir_all(dir.join("themes")).unwrap();
    fs::write(dir.join("config.toml"), "theme = \"nocturno\"\n").unwrap();

    let (tx, rx) = mpsc::channel();
    let _watcher = watch(
        &dir,
        Waker::new(move || {
            let _ = tx.send(Instant::now());
        }),
    );

    std::thread::sleep(Duration::from_millis(30));
    let t0 = Instant::now();
    fs::write(dir.join("config.toml"), "theme = \"papel\"\n").unwrap();
    let woke = rx
        .recv_timeout(Duration::from_secs(1))
        .expect("wake timeout");
    let loaded = load(&dir);
    let total = t0.elapsed();
    let wake_ms = woke.duration_since(t0).as_secs_f64() * 1000.0;
    let total_ms = total.as_secs_f64() * 1000.0;

    let _ = fs::remove_dir_all(&dir);
    println!(
        "wake_ms={wake_ms:.3} total_ms={total_ms:.3} theme={:?} errors={}",
        loaded.config.theme,
        loaded.errors.len()
    );
}
