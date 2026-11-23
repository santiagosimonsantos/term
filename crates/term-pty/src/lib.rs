#[cfg(unix)]
mod unix;

#[cfg(unix)]
pub use unix::{Pty, SpawnOptions, private_file};
