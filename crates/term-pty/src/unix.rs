use std::collections::HashMap;
use std::ffi::{CStr, OsStr, OsString};
use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::OpenOptionsExt;
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::Duration;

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
        let slave_name = unsafe { libc::ptsname(fd) };
        if slave_name.is_null() {
            return Err(io::Error::last_os_error());
        }
        let slave_name = unsafe { CStr::from_ptr(slave_name) }.to_owned();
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
                default_program = std::env::var_os("SHELL")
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
            command.pre_exec(move || {
                if libc::setsid() < 0 {
                    return Err(io::Error::last_os_error());
                }
                let fd = libc::open(slave_name.as_ptr(), libc::O_RDWR | libc::O_CLOEXEC);
                if fd < 0 {
                    return Err(io::Error::last_os_error());
                }
                for target in 0..=2 {
                    if libc::dup2(fd, target) < 0 {
                        let error = io::Error::last_os_error();
                        libc::close(fd);
                        return Err(error);
                    }
                }
                if fd > 2 {
                    libc::close(fd);
                }
                Ok(())
            });
        }
        let child = command.spawn()?;
        let pid = child.id();
        Ok(Self { master, child, pid })
    }

    pub fn reader(&mut self) -> &mut File {
        &mut self.master
    }

    pub fn write(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.master.write_all(bytes)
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
    use super::{Pty, SpawnOptions};
    use std::ffi::OsString;
    use std::io::{self, Read};

    fn command(args: &[&str]) -> SpawnOptions {
        SpawnOptions {
            program: Some(OsString::from("sh")),
            args: args.iter().map(OsString::from).collect(),
            ..SpawnOptions::default()
        }
    }

    fn read_all(pty: &mut Pty) -> io::Result<Vec<u8>> {
        let mut output = Vec::new();
        let mut buffer = [0; 256];
        loop {
            match pty.reader().read(&mut buffer) {
                Ok(0) => return Ok(output),
                Ok(length) => output.extend_from_slice(&buffer[..length]),
                Err(error) if error.raw_os_error() == Some(libc::EIO) => return Ok(output),
                Err(error) => return Err(error),
            }
        }
    }

    #[test]
    fn reads_child_output() {
        let mut pty = Pty::spawn(&command(&["-c", "echo hola"])).unwrap();
        let output = read_all(&mut pty).unwrap();
        assert!(String::from_utf8_lossy(&output).contains("hola"));
    }

    #[test]
    fn resizes_terminal() {
        let mut pty = Pty::spawn(&command(&["-c", "read line; stty size"])).unwrap();
        pty.resize(100, 30, 0, 0).unwrap();
        pty.write(b"\n").unwrap();
        let output = read_all(&mut pty).unwrap();
        assert!(String::from_utf8_lossy(&output).contains("30 100"));
    }

    #[test]
    fn drop_terminates_and_reaps_child() {
        let pty = Pty::spawn(&command(&["-c", "sleep 30"])).unwrap();
        let pid = pty.pid() as libc::pid_t;
        drop(pty);
        assert_eq!(unsafe { libc::kill(pid, 0) }, -1);
    }
}
