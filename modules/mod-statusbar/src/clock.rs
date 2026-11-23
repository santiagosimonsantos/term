use std::process::Command;
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use term_core::Waker;

const MIN_SLEEP: Duration = Duration::from_millis(50);
const BOUNDARY_BUFFER_NS: u64 = 50_000_000;

struct ClockShared {
    stop: bool,
    time: String,
}

pub(crate) struct ClockHandle {
    shared: Arc<(Mutex<ClockShared>, Condvar)>,
    thread: Option<JoinHandle<()>>,
}

impl ClockHandle {
    pub(crate) fn start(waker: Waker) -> Self {
        Self::start_with(waker, read_local_hh_mm, until_next_minute)
    }

    fn start_with(
        waker: Waker,
        reader: impl Fn() -> String + Send + 'static,
        next_wait: impl Fn() -> Duration + Send + 'static,
    ) -> Self {
        let initial = reader();
        let shared = Arc::new((
            Mutex::new(ClockShared {
                stop: false,
                time: initial,
            }),
            Condvar::new(),
        ));
        let bg = shared.clone();
        let spawn = move || {
            loop {
                let wait = next_wait().max(MIN_SLEEP);
                let guard =
                    bg.0.lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                let (guard, _) =
                    bg.1.wait_timeout_while(guard, wait, |state| !state.stop)
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                if guard.stop {
                    break;
                }
                drop(guard);

                let current = reader();
                let mut guard =
                    bg.0.lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                if guard.stop {
                    break;
                }
                if current != guard.time {
                    guard.time = current;
                    drop(guard);
                    waker.wake();
                }
            }
        };
        let thread = thread::Builder::new()
            .name("statusbar-clock".into())
            .spawn(spawn)
            .ok();
        Self { shared, thread }
    }

    pub(crate) fn current(&self) -> String {
        self.shared
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .time
            .clone()
    }

    #[cfg(test)]
    pub(crate) fn set_time_for_test(&self, time: &str) {
        self.shared
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .time = time.to_owned();
    }
}

impl Drop for ClockHandle {
    fn drop(&mut self) {
        {
            let mut guard = self
                .shared
                .0
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            guard.stop = true;
            self.shared.1.notify_all();
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn until_next_minute() -> Duration {
    let Ok(now) = SystemTime::now().duration_since(UNIX_EPOCH) else {
        return Duration::from_secs(60);
    };
    let rem_secs = 60 - (now.as_secs() % 60);
    let wait_ns = rem_secs
        .saturating_mul(1_000_000_000)
        .saturating_sub(u64::from(now.subsec_nanos()))
        .saturating_add(BOUNDARY_BUFFER_NS);
    Duration::from_nanos(wait_ns).max(MIN_SLEEP)
}

fn read_local_hh_mm() -> String {
    if let Ok(out) = Command::new("date").arg("+%H:%M").output()
        && out.status.success()
    {
        let text = String::from_utf8_lossy(&out.stdout);
        let trimmed = text.trim();
        if is_hh_mm(trimmed) {
            return trimmed.to_owned();
        }
    }
    utc_hh_mm(SystemTime::now())
}

fn is_hh_mm(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 5
        && b[0].is_ascii_digit()
        && b[1].is_ascii_digit()
        && b[2] == b':'
        && b[3].is_ascii_digit()
        && b[4].is_ascii_digit()
}

fn utc_hh_mm(now: SystemTime) -> String {
    let secs = now
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let mins = (secs / 60) % 60;
    let hours = (secs / 3600) % 24;
    format!("{hours:02}:{mins:02}")
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;

    #[test]
    fn utc_fallback_formats_hh_mm() {
        let t = UNIX_EPOCH + Duration::from_secs(13 * 3600 + 7 * 60 + 42);
        assert_eq!(utc_hh_mm(t), "13:07");
    }

    #[test]
    fn clock_thread_wakes_only_when_minute_changes() {
        let wakes = Arc::new(AtomicUsize::new(0));
        let ticks = Arc::new(AtomicUsize::new(0));
        let wakes_clone = wakes.clone();
        let ticks_clone = ticks.clone();

        let clock = ClockHandle::start_with(
            Waker::new(move || {
                wakes_clone.fetch_add(1, Ordering::SeqCst);
            }),
            move || {
                let n = ticks_clone.fetch_add(1, Ordering::SeqCst);
                if n < 3 {
                    "12:34".to_owned()
                } else {
                    "12:35".to_owned()
                }
            },
            || Duration::from_millis(10),
        );

        assert_eq!(clock.current(), "12:34");
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        while wakes.load(Ordering::SeqCst) == 0 && std::time::Instant::now() < deadline {
            thread::sleep(Duration::from_millis(10));
        }

        assert_eq!(clock.current(), "12:35");
        assert_eq!(wakes.load(Ordering::SeqCst), 1);
    }
}
