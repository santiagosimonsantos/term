# Hooks de estado por panel

`term-hook.sh` escribe atómicamente `panes/<TERM_PANE>.json` bajo `~/.local/state/term/` (Linux) o `~/Library/Application Support/term/` (macOS). Requiere `jq` y `TERM_PANE` numérico; si falta, no escribe y sale 0. Los errores van a stderr y también salen con 0. Los campos sin fuente se omiten. El archivo temporal queda en el mismo directorio y se publica con `mv`.

En el `settings.json` del proyecto Claude Code, añade un hook de tipo `command` al evento correspondiente. Repite la misma entrada para `SessionStart`, `UserPromptSubmit`, `PreToolUse`, `PostToolUse`, `PostToolUseFailure`, `Notification`, `PermissionRequest`, `Stop` y `SessionEnd`:

```json
{"hooks":{"UserPromptSubmit":[{"hooks":[{"type":"command","command":"TERM_HOOK_AGENT=claude /ruta/absoluta/tools/hooks/term-hook.sh"}]}]}}
```

El hook lee el JSON del evento por stdin. `CLAUDE_CONFIG_DIR` se guarda como el nombre de la cuenta; `model`, `effort`, `context_window.used_percentage` y `cwd` se toman del payload si existen. `state` se mapea así: inicio/prompt/herramienta → `working`; notificación/permiso → `waiting`; fallo de herramienta → `error`; Stop/SessionEnd → `done`.

Para Codex CLI, en `~/.codex/config.toml` configura su notificador:

```toml
notify = ["env", "TERM_HOOK_AGENT=codex", "/ruta/absoluta/tools/hooks/term-hook.sh"]
```

Codex entrega el aviso JSON como primer argumento; el evento `agent-turn-complete` se guarda como `done`. No se modifica la configuración durante la instalación de este hook.

La ayuda local de `agy --help` (CLI 1.5.15) no expone un callback `hooks`/`notify`; no hay instalación automática verificada para agy y su estado queda **sin medir**. El script acepta `TERM_HOOK_AGENT=agy` si un callback compatible está disponible.

Pruebas sintéticas: `sh tools/hooks/test.sh`. Medida local de latencia: `evidence/codex/hooks-timing.txt`.
