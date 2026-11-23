use std::collections::HashMap;
use std::ffi::{CStr, OsStr, OsString};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::ffi::OsStrExt;
#[cfg(target_os = "linux")]
use std::os::unix::fs::DirBuilderExt;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::Duration;

#[cfg(target_os = "macos")]
const TIOCSCTTY: libc::c_ulong = 0x20007461;
#[cfg(not(target_os = "macos"))]
const TIOCSCTTY: libc::c_ulong = libc::TIOCSCTTY as libc::c_ulong;
static PTSNAME_LOCK: Mutex<()> = Mutex::new(());
static PRIVATE_FILE_ID: AtomicU64 = AtomicU64::new(1);

pub fn private_file(
    dir: Option<&std::path::Path>,
    prefix: &str,
    bytes: &[u8],
) -> io::Result<PathBuf> {
    let validate_dir = |path: &std::path::Path, set_mode: bool| -> io::Result<()> {
        let metadata = fs::symlink_metadata(path)?;
        if !metadata.is_dir() || metadata.uid() != unsafe { libc::geteuid() } {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "private file directory is not owned by the current user",
            ));
        }
        if set_mode {
            fs::set_permissions(path, fs::Permissions::from_mode(0o700))?;
        } else if metadata.permissions().mode() & 0o777 != 0o700 {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "private file directory is not mode 0700",
            ));
        }
        Ok(())
    };
    let dir = if let Some(dir) = dir {
        fs::create_dir_all(dir)?;
        validate_dir(dir, true)?;
        dir.to_owned()
    } else {
        #[cfg(target_os = "linux")]
        {
            if let Some(runtime) =
                std::env::var_os("XDG_RUNTIME_DIR").filter(|path| !path.is_empty())
            {
                let dir = PathBuf::from(runtime).join("term/paste");
                fs::create_dir_all(&dir)?;
                validate_dir(&dir, true)?;
                dir
            } else {
                let root =
                    std::env::temp_dir().join(format!("term-{}", unsafe { libc::geteuid() }));
                let root_created = match fs::DirBuilder::new().mode(0o700).create(&root) {
                    Ok(()) => true,
                    Err(error) if error.kind() == io::ErrorKind::AlreadyExists => false,
                    Err(error) => return Err(error),
                };
                validate_dir(&root, root_created)?;
                let dir = root.join("paste");
                let dir_created = match fs::DirBuilder::new().mode(0o700).create(&dir) {
                    Ok(()) => true,
                    Err(error) if error.kind() == io::ErrorKind::AlreadyExists => false,
                    Err(error) => return Err(error),
                };
                validate_dir(&dir, dir_created)?;
                dir
            }
        }
        #[cfg(not(target_os = "linux"))]
        {
            let dir = std::env::temp_dir();
            validate_dir(&dir, false)?;
            dir
        }
    };
    for _ in 0..100 {
        let id = PRIVATE_FILE_ID.fetch_add(1, Ordering::Relaxed);
        let path = dir.join(format!("{prefix}-{}-{id}", std::process::id()));
        let mut file = match OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)
        {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        };
        let result = file
            .write_all(bytes)
            .and_then(|()| file.set_permissions(fs::Permissions::from_mode(0o600)));
        if let Err(error) = result {
            let _ = fs::remove_file(&path);
            return Err(error);
        }
        return Ok(path);
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "could not allocate a private file",
    ))
}

pub struct SpawnOptions {
    pub program: Option<OsString>,
    pub args: Vec<OsString>,
    pub cwd: Option<PathBuf>,
    pub env: HashMap<OsString, OsString>,
    pub cols: u16,
    pub rows: u16,
    pub px_w: u16,
    pub px_h: u16,
}

impl Default for SpawnOptions {
    fn default() -> Self {
        Self {
            program: None,
            args: Vec::new(),
            cwd: None,
            env: HashMap::new(),
            cols: 80,
            rows: 24,
            px_w: 0,
            px_h: 0,
        }
    }
}

pub struct Pty {
    master: File,
    child: Child,
    pid: u32,
}

impl Pty {
    pub fn spawn(options: &SpawnOptions) -> io::Result<Self> {
        let fd = unsafe { libc::posix_openpt(libc::O_RDWR | libc::O_NOCTTY | libc::O_CLOEXEC) };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        let master = unsafe { File::from_raw_fd(fd) };
        if unsafe { libc::grantpt(fd) } < 0 || unsafe { libc::unlockpt(fd) } < 0 {
            return Err(io::Error::last_os_error());
        }
        let slave_name = {
            let _guard = PTSNAME_LOCK
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            let name = unsafe { libc::ptsname(fd) };
            if name.is_null() {
                return Err(io::Error::last_os_error());
            }
            unsafe { CStr::from_ptr(name) }.to_owned()
        };
        let slave_path = OsStr::from_bytes(slave_name.as_bytes());
        let slave = OpenOptions::new()
            .read(true)
            .write(true)
            .custom_flags(libc::O_NOCTTY | libc::O_CLOEXEC)
            .open(slave_path)?;
        resize_fd(fd, options.cols, options.rows, options.px_w, options.px_h)?;

        let default_program;
        let program = match options.program.as_deref() {
            Some(program) => program,
            None => {
                default_program = options
                    .env
                    .get(OsStr::new("SHELL"))
                    .cloned()
                    .or_else(|| std::env::var_os("SHELL"))
                    .filter(|value| !value.is_empty())
                    .unwrap_or_else(|| OsString::from("/bin/sh"));
                &default_program
            }
        };
        let mut command = Command::new(program);
        let mut args = options.args.clone();
        if options.program.is_none() {
            args.insert(0, OsString::from("-l"));
        }
        command.args(args);
        if let Some(cwd) = &options.cwd {
            command.current_dir(cwd);
        }
        command.envs(&options.env).env("TERM", "xterm-256color");
        command.stdin(Stdio::from(slave.try_clone()?));
        command.stdout(Stdio::from(slave.try_clone()?));
        command.stderr(Stdio::from(slave));
        unsafe {
            command.pre_exec(|| {
                if libc::setsid() < 0 {
                    return Err(io::Error::last_os_error());
                }
                if libc::ioctl(libc::STDIN_FILENO, TIOCSCTTY, 0) < 0 {
                    return Err(io::Error::last_os_error());
                }
                Ok(())
            });
        }
        let child = command.spawn()?;
        let pid = child.id();
        drop(command);
        Ok(Self { master, child, pid })
    }

    pub fn reader(&self) -> io::Result<File> {
        self.master.try_clone()
    }

    pub fn write(&self, bytes: &[u8]) -> io::Result<()> {
        (&self.master).write_all(bytes)
    }

    pub fn resize(&self, cols: u16, rows: u16, px_w: u16, px_h: u16) -> io::Result<()> {
        resize_fd(self.master.as_raw_fd(), cols, rows, px_w, px_h)
    }

    pub fn pid(&self) -> u32 {
        self.pid
    }
}

impl Drop for Pty {
    fn drop(&mut self) {
        unsafe {
            libc::kill(-(self.pid as libc::pid_t), libc::SIGHUP);
        }
        for _ in 0..50 {
            match self.child.try_wait() {
                Ok(Some(_)) => return,
                Ok(None) => thread::sleep(Duration::from_millis(10)),
                Err(_) => break,
            }
        }
        unsafe {
            libc::kill(-(self.pid as libc::pid_t), libc::SIGKILL);
        }
        let _ = self.child.wait();
    }
}

fn resize_fd(fd: libc::c_int, cols: u16, rows: u16, px_w: u16, px_h: u16) -> io::Result<()> {
    let size = libc::winsize {
        ws_row: rows,
        ws_col: cols,
        ws_xpixel: px_w,
        ws_ypixel: px_h,
    };
    if unsafe { libc::ioctl(fd, libc::TIOCSWINSZ, &size) } < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{Pty, SpawnOptions, private_file};
    use std::ffi::OsString;
    use std::fs;
    use std::io::{self, Read};
    use std::os::fd::AsRawFd;
    #[cfg(target_os = "linux")]
    use std::os::unix::fs::MetadataExt;
    use std::os::unix::fs::PermissionsExt;
    #[cfg(target_os = "linux")]
    use std::path::PathBuf;
    #[cfg(target_os = "linux")]
    use std::process::Command;
    use std::thread;
    use std::time::{Duration, Instant};

    fn command(args: &[&str]) -> SpawnOptions {
        SpawnOptions {
            program: Some(OsString::from("sh")),
            args: args.iter().map(OsString::from).collect(),
            ..SpawnOptions::default()
        }
    }

    fn read_all(reader: &mut std::fs::File) -> io::Result<Vec<u8>> {
        let mut output = Vec::new();
        let mut buffer = [0; 256];
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(io::ErrorKind::TimedOut.into());
            }
            let mut descriptor = libc::pollfd {
                fd: reader.as_raw_fd(),
                events: libc::POLLIN | libc::POLLHUP,
                revents: 0,
            };
            let timeout = remaining.as_millis().min(i32::MAX as u128) as i32;
            let ready = unsafe { libc::poll(&mut descriptor, 1, timeout) };
            if ready == 0 {
                return Err(io::ErrorKind::TimedOut.into());
            }
            if ready < 0 {
                let error = io::Error::last_os_error();
                if error.kind() == io::ErrorKind::Interrupted {
                    continue;
                }
                return Err(error);
            }
            match reader.read(&mut buffer) {
                Ok(0) => return Ok(output),
                Ok(length) => output.extend_from_slice(&buffer[..length]),
                Err(error) if error.raw_os_error() == Some(libc::EIO) => return Ok(output),
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(error) => return Err(error),
            }
        }
    }

    #[test]
    fn reads_child_output() {
        let pty = Pty::spawn(&command(&["-c", "echo hola"])).unwrap();
        let mut reader = pty.reader().unwrap();
        let output = read_all(&mut reader).unwrap();
        assert!(String::from_utf8_lossy(&output).contains("hola"));
    }

    #[test]
    fn resizes_terminal() {
        let pty = Pty::spawn(&command(&[
            "-c",
            "read line; stty size; printf '%s\\n' \"$line\"",
        ]))
        .unwrap();
        let mut reader = pty.reader().unwrap();
        let reader_thread = thread::spawn(move || read_all(&mut reader));
        pty.resize(100, 30, 0, 0).unwrap();
        pty.write(b"hola\n").unwrap();
        let output = reader_thread.join().unwrap().unwrap();
        let output = String::from_utf8_lossy(&output);
        assert!(output.contains("30 100"));
        assert!(output.contains("hola"));
    }

    #[test]
    fn drop_terminates_and_reaps_child() {
        let pty = Pty::spawn(&command(&["-c", "sleep 30"])).unwrap();
        let pid = pty.pid() as libc::pid_t;
        drop(pty);
        assert_eq!(unsafe { libc::kill(pid, 0) }, -1);
    }

    #[test]
    fn defaults_to_login_shell_and_sets_term() {
        let mut options = SpawnOptions::default();
        options.env.insert("SHELL".into(), "/bin/sh".into());
        let pty = Pty::spawn(&options).unwrap();
        let mut reader = pty.reader().unwrap();
        let reader_thread = thread::spawn(move || read_all(&mut reader));
        pty.write(b"printf '%s\\n' \"$TERM\"; exit\n").unwrap();
        let output = reader_thread.join().unwrap().unwrap();
        assert!(String::from_utf8_lossy(&output).contains("xterm-256color"));
    }

    #[test]
    fn private_file_uses_private_permissions() {
        let dir = std::env::temp_dir().join(format!("term-pty-private-{}", std::process::id()));
        let path = private_file(Some(&dir), "term-pty-private", b"private contents").unwrap();
        assert_eq!(
            fs::metadata(&dir).unwrap().permissions().mode() & 0o777,
            0o700
        );
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert_eq!(fs::read(&path).unwrap(), b"private contents");
        fs::remove_file(path).unwrap();
        fs::remove_dir(dir).unwrap();
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn private_file_xdg_child() {
        let Some(root) = std::env::var_os("TERM_PASTE_TEST_ROOT") else {
            return;
        };
        let root = PathBuf::from(root);
        let path = private_file(None, "runtime-test", b"contents").unwrap();
        let expected = root.join("term/paste");
        assert_eq!(path.parent(), Some(expected.as_path()));
        assert_eq!(fs::read(&path).unwrap(), b"contents");
        fs::remove_file(path).unwrap();
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn private_file_uses_xdg_runtime_path() {
        let root = std::env::temp_dir().join(format!("term-pty-xdg-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let status = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "unix::tests::private_file_xdg_child"])
            .env("TERM_PASTE_TEST_ROOT", &root)
            .env("XDG_RUNTIME_DIR", &root)
            .status()
            .unwrap();
        assert!(status.success());
        fs::remove_dir_all(root).unwrap();
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn private_file_temp_child() {
        let Some(root) = std::env::var_os("TERM_PASTE_TEST_ROOT") else {
            return;
        };
        let root = PathBuf::from(root);
        let path = private_file(None, "temp-test", b"contents").unwrap();
        let uid = fs::metadata(&root).unwrap().uid();
        let expected = root.join(format!("term-{uid}/paste"));
        assert_eq!(path.parent(), Some(expected.as_path()));
        fs::remove_file(path).unwrap();
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn private_file_falls_back_to_private_temp_subdir() {
        let root = std::env::temp_dir().join(format!("term-pty-temp-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let status = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "unix::tests::private_file_temp_child"])
            .env("TERM_PASTE_TEST_ROOT", &root)
            .env("TMPDIR", &root)
            .env_remove("XDG_RUNTIME_DIR")
            .status()
            .unwrap();
        assert!(status.success());
        fs::remove_dir_all(root).unwrap();
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn private_file_rejects_fallback_child() {
        if std::env::var_os("TERM_PASTE_REJECT_TEST").is_some() {
            assert!(private_file(None, "rejected", b"contents").is_err());
        }
    }

    #[cfg(target_os = "linux")]
    fn assert_fallback_rejected(root: &std::path::Path) {
        let status = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "unix::tests::private_file_rejects_fallback_child",
            ])
            .env("TERM_PASTE_REJECT_TEST", "1")
            .env("TMPDIR", root)
            .env_remove("XDG_RUNTIME_DIR")
            .status()
            .unwrap();
        assert!(status.success());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn private_file_rejects_insecure_fallback_directories() {
        let base = std::env::temp_dir().join(format!("term-pty-fallback-{}", std::process::id()));
        fs::create_dir(&base).unwrap();
        let uid = fs::metadata(&base).unwrap().uid();

        let public_root = base.join("public");
        fs::create_dir(&public_root).unwrap();
        let public_dir = public_root.join(format!("term-{uid}"));
        fs::create_dir(&public_dir).unwrap();
        fs::set_permissions(&public_dir, fs::Permissions::from_mode(0o755)).unwrap();
        assert_fallback_rejected(&public_root);
        assert!(!public_dir.join("paste").exists());

        let link_root = base.join("link");
        fs::create_dir(&link_root).unwrap();
        let target = link_root.join("target");
        fs::create_dir(&target).unwrap();
        std::os::unix::fs::symlink(&target, link_root.join(format!("term-{uid}"))).unwrap();
        assert_fallback_rejected(&link_root);
        assert!(!target.join("paste").exists());

        fs::remove_dir_all(base).unwrap();
    }
}
