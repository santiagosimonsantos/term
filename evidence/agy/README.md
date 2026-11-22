# Evidencia T-5 (`term-platform`)

- `$XDG_SESSION_TYPE`: `wayland`
- Compositor: `Hyprland 0.57.2` (`WAYLAND_DISPLAY=wayland-1`)
- Capturas tomadas de nuestra propia ventana (`examples/window.rs` tras el último cambio de código en `crates/term-platform/`):
  - `wayland-opacity-1.0.png`: fondo opaco (`opacity = 1.0`), borde redondeado y texto nítido.
  - `wayland-opacity-0.85.png`: fondo translúcido (`opacity = 0.85`) con desenfoque del compositor (`blur = true`) y texto opaco y nítido.
- Nota sobre entrada interactiva en captura: en las capturas aparece el prompt vacío (`> _`) porque no hay `wtype`/`ydotool` instalados y se denegó el permiso para probar la sintaxis Lua de `hyprctl repl 'hl.dispatch(hl.dsp.send_shortcut())'`; la traducción con `Ctrl+Alt` (AltGr) está cubierta por test unitario en `crates/term-platform/src/keys.rs` (`ctrl_alt_altgr_emits_printable_text`).
