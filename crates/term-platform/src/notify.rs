use std::ffi::OsString;
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;

use term_core::{SlotId, Waker};

const MAX_PENDING: usize = 16;

#[cfg(target_os = "macos")]
const PROGRAM: &str = "osascript";
#[cfg(not(target_os = "macos"))]
const PROGRAM: &str = "notify-send";

#[cfg(target_os = "macos")]
fn args(title: &str, body: &str) -> Vec<String> {
    const SCRIPT: &str =
        "on run argv\ndisplay notification (item 2 of argv) with title (item 1 of argv)\nend run";
    vec!["-e".into(), SCRIPT.into(), title.into(), body.into()]
}

#[cfg(not(target_os = "macos"))]
fn args(title: &str, body: &str) -> Vec<String> {
    vec![
        "--app-name=term".into(),
        "--action=default=Open".into(),
        "--".into(),
        title.into(),
        body.into(),
    ]
}

pub struct Notifier {
    program: OsString,
    waker: Waker,
    clicks_tx: Sender<SlotId>,
    clicks: Receiver<SlotId>,
    pending: Arc<AtomicUsize>,
}

impl Notifier {
    pub fn new(waker: Waker) -> Self {
        Self::with_program(PROGRAM, waker)
    }

    fn with_program(program: impl Into<OsString>, waker: Waker) -> Self {
        let (clicks_tx, clicks) = mpsc::channel();
        Self {
            program: program.into(),
            waker,
            clicks_tx,
            clicks,
            pending: Arc::new(AtomicUsize::new(0)),
        }
    }

    pub fn notify(&self, title: &str, body: &str, slot: Option<SlotId>) -> Result<(), String> {
        if self.pending.load(Ordering::SeqCst) >= MAX_PENDING {
            return Err("too many open notifications".into());
        }
        let child = Command::new(&self.program)
            .args(args(title, body))
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("notify: {}: {e}", self.program.to_string_lossy()))?;
        self.pending.fetch_add(1, Ordering::SeqCst);
        let (pending, tx, waker) = (
            self.pending.clone(),
            self.clicks_tx.clone(),
            self.waker.clone(),
        );
        thread::spawn(move || {
            let clicked = child
                .wait_with_output()
                .is_ok_and(|out| String::from_utf8_lossy(&out.stdout).trim() == "default");
            if let (true, Some(slot)) = (clicked, slot) {
                let _ = tx.send(slot);
                waker.wake();
            }
            pending.fetch_sub(1, Ordering::SeqCst);
        });
        Ok(())
    }

    pub fn take_clicks(&self) -> Vec<SlotId> {
        self.clicks.try_iter().collect()
    }
}

#[cfg(all(test, unix))]
mod tests {
    use std::os::unix::fs::PermissionsExt;
    use std::path::PathBuf;
    use std::time::{Duration, Instant};

    use super::*;

    fn wait_until(what: &str, cond: impl Fn() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while !cond() {
            assert!(Instant::now() < deadline, "timed out waiting for {what}");
            thread::sleep(Duration::from_millis(10));
        }
    }

    fn fake_program(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("term-notify-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("fake-notify");
        std::fs::write(
            &path,
            "#!/bin/sh\nprintf '%s\\n' \"$@\" > \"$0.args\"\ncase \"$*\" in *click*) echo default ;; esac\n",
        )
        .unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn linux_command_has_default_action_and_protects_dashes() {
        assert_eq!(
            args("-t", "body"),
            [
                "--app-name=term",
                "--action=default=Open",
                "--",
                "-t",
                "body"
            ]
        );
    }

    #[test]
    fn click_on_default_action_reports_slot_and_wakes_once() {
        let program = fake_program("click");
        let wakes = Arc::new(AtomicUsize::new(0));
        let w = wakes.clone();
        let notifier = Notifier::with_program(
            &program,
            Waker::new(move || {
                w.fetch_add(1, Ordering::SeqCst);
            }),
        );

        notifier.notify("click", "hello", Some(SlotId(7))).unwrap();
        wait_until("click", || wakes.load(Ordering::SeqCst) == 1);
        assert_eq!(notifier.take_clicks(), [SlotId(7)]);
        let recorded = std::fs::read_to_string(format!("{}.args", program.display())).unwrap();
        let expected = args("click", "hello").join("\n");
        assert_eq!(
            recorded.lines().collect::<Vec<_>>(),
            expected.lines().collect::<Vec<_>>()
        );

        notifier.notify("quiet", "hello", Some(SlotId(8))).unwrap();
        notifier.notify("click", "no slot", None).unwrap();
        wait_until("children to exit", || {
            notifier.pending.load(Ordering::SeqCst) == 0
        });
        assert!(notifier.take_clicks().is_empty());
        assert_eq!(wakes.load(Ordering::SeqCst), 1);
        let _ = std::fs::remove_dir_all(program.parent().unwrap());
    }

    #[test]
    fn missing_program_is_an_error_and_pending_is_bounded() {
        let notifier = Notifier::with_program("/nonexistent/notify", Waker::new(|| {}));
        assert!(
            notifier
                .notify("a", "b", None)
                .unwrap_err()
                .contains("notify")
        );
        notifier.pending.store(MAX_PENDING, Ordering::SeqCst);
        assert_eq!(
            notifier.notify("a", "b", None),
            Err("too many open notifications".into())
        );
    }
}
