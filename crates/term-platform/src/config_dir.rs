use std::ffi::OsStr;
use std::path::{Path, PathBuf};

pub fn config_dir() -> PathBuf {
    let xdg = std::env::var_os("XDG_CONFIG_HOME");
    let home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"));
    resolve_config_dir(xdg.as_deref(), home.as_deref(), cfg!(target_os = "macos"))
}

fn resolve_config_dir(xdg: Option<&OsStr>, home: Option<&OsStr>, is_macos: bool) -> PathBuf {
    if let Some(dir) = xdg
        .filter(|v| !v.is_empty())
        .map(Path::new)
        .filter(|p| p.is_absolute())
    {
        return dir.join("term");
    }
    let Some(home) = home.filter(|v| !v.is_empty()) else {
        return PathBuf::from(".config").join("term");
    };
    let home = Path::new(home);
    let dot_config = home.join(".config").join("term");
    if is_macos && !dot_config.exists() {
        return home
            .join("Library")
            .join("Application Support")
            .join("term");
    }
    dot_config
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uses_xdg_when_present() {
        let p = resolve_config_dir(
            Some(OsStr::new("/tmp/xdg")),
            Some(OsStr::new("/home/u")),
            false,
        );
        assert_eq!(p, PathBuf::from("/tmp/xdg/term"));
    }

    #[test]
    fn ignores_relative_xdg_config_home() {
        let p = resolve_config_dir(
            Some(OsStr::new("relative/config")),
            Some(OsStr::new("/home/u")),
            false,
        );
        assert_eq!(p, PathBuf::from("/home/u/.config/term"));
    }

    #[test]
    fn defaults_to_dot_config_on_linux() {
        let p = resolve_config_dir(None, Some(OsStr::new("/home/u")), false);
        assert_eq!(p, PathBuf::from("/home/u/.config/term"));
    }

    #[test]
    fn defaults_to_app_support_on_macos_when_dot_config_missing() {
        let p = resolve_config_dir(
            None,
            Some(OsStr::new("/nonexistent-home-term-platform")),
            true,
        );
        assert_eq!(
            p,
            PathBuf::from("/nonexistent-home-term-platform/Library/Application Support/term")
        );
    }
}
