mod clipboard;
mod config_dir;
mod keys;
mod notify;
mod window;

pub use clipboard::Clipboard;
pub use config_dir::config_dir;
pub use keys::{
    from_winit_key_event, translate_cursor, translate_ime, translate_key, translate_mods,
    translate_mouse_button, translate_mouse_input, translate_wheel,
};
pub use notify::Notifier;
pub use window::{
    Decorations, GpuSurface, PlatformApp, PlatformWake, WindowContext, WindowOptions,
    create_window, make_waker, run,
};

pub fn default_keys() -> &'static [(&'static str, &'static str)] {
    #[cfg(target_os = "macos")]
    {
        &[
            ("cmd+t", "tab.new"),
            ("cmd+w", "pane.close"),
            ("cmd+shift+]", "tab.next"),
            ("cmd+shift+[", "tab.prev"),
            ("cmd+d", "pane.split right"),
            ("cmd+shift+d", "pane.split down"),
            ("cmd+alt+left", "pane.focus left"),
            ("cmd+alt+right", "pane.focus right"),
            ("cmd+alt+up", "pane.focus up"),
            ("cmd+alt+down", "pane.focus down"),
            ("cmd+b", "layout.toggle sidebar"),
            ("cmd+=", "font.size +1"),
            ("cmd+-", "font.size -1"),
            ("cmd+0", "font.size reset"),
        ]
    }
    #[cfg(not(target_os = "macos"))]
    {
        &[
            ("ctrl+shift+t", "tab.new"),
            ("ctrl+shift+w", "pane.close"),
            ("ctrl+tab", "tab.next"),
            ("ctrl+shift+tab", "tab.prev"),
            ("ctrl+shift+d", "pane.split right"),
            ("ctrl+shift+e", "pane.split down"),
            ("ctrl+alt+left", "pane.focus left"),
            ("ctrl+alt+right", "pane.focus right"),
            ("ctrl+alt+up", "pane.focus up"),
            ("ctrl+alt+down", "pane.focus down"),
            ("ctrl+shift+b", "layout.toggle sidebar"),
            ("ctrl+=", "font.size +1"),
            ("ctrl+-", "font.size -1"),
            ("ctrl+0", "font.size reset"),
        ]
    }
}
