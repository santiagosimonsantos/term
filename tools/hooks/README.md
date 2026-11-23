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

Para Agy CLI, añade una entrada con nombre propio al `hooks.json` del customization root que carga el CLI (la documentación usa `.agents/hooks.json` como ejemplo). Repite el handler para los eventos que aparecen aquí:

```json
{"term-state":{"SessionStart":[{"type":"command","command":"TERM_HOOK_AGENT=agy /ruta/absoluta/tools/hooks/term-hook.sh"}],"PreToolUse":[{"matcher":"*","hooks":[{"type":"command","command":"TERM_HOOK_AGENT=agy /ruta/absoluta/tools/hooks/term-hook.sh"}]}],"PostToolUse":[{"matcher":"*","hooks":[{"type":"command","command":"TERM_HOOK_AGENT=agy /ruta/absoluta/tools/hooks/term-hook.sh"}]}],"PreInvocation":[{"type":"command","command":"TERM_HOOK_AGENT=agy /ruta/absoluta/tools/hooks/term-hook.sh"}],"PostInvocation":[{"type":"command","command":"TERM_HOOK_AGENT=agy /ruta/absoluta/tools/hooks/term-hook.sh"}],"Stop":[{"type":"command","command":"TERM_HOOK_AGENT=agy /ruta/absoluta/tools/hooks/term-hook.sh"}]}}
```

La fuente es la documentación local `agy-customizations/docs/hooks.md`. Agy entrega `hookEventName`, `modelName` y `cwd` en camelCase, y espera un objeto JSON por stdout; el hook devuelve `{}`. `SessionStart`, herramientas e invocaciones activan `working`; `Stop` activa `done` (o `waiting` si `fullyIdle` es falso, `error` si la terminación reporta error). No se usa `SubagentStop` como fin de la sesión. Claude y Codex aceptan sus respectivos payloads en snake_case.

`since` se conserva mientras el estado no cambie. `branch` se calcula desde `cwd` del payload y, si falta, desde el directorio actual. `TERM_PANE` se normaliza quitando ceros iniciales. Eventos vacíos o desconocidos no alteran el estado.

Pruebas sintéticas: `sh tools/hooks/test.sh`. Medida local de latencia: `evidence/codex/hooks-timing.txt`.
