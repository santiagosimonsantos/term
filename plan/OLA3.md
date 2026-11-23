# Ola 3: agentes — propuesta (pendiente de aprobación)

Criterio de cierre (ARQUITECTURA §11): barra lateral como la captura de referencia (`assets/HXqFtqPXgAAf9KE.jpeg`).

## Contratos nuevos

| Pieza | Contrato |
|---|---|
| Identidad del panel | `mod-shell` exporta a cada shell `TERM_PANE=<slot>` (además de `TERM_SOCKET`). |
| Estado por panel | Un script de hooks de Claude Code (`tools/hooks/term-hook.sh`, POSIX sh) escribe `<estado>/panes/<TERM_PANE>.json` de forma atómica (`tmp` + `mv`): `{"pane", "account" (CLAUDE_CONFIG_DIR), "model", "effort", "context_pct", "cwd", "branch", "state": "working\|waiting\|error\|done", "since"}`. `<estado>` = `~/.local/state/term/` (Linux) o `~/Library/Application Support/term/` (macOS). codex y agy: «sin medir» hasta tener fuente. |
| `agents.state` | `mod-agents` vigila `<estado>/panes/` en su hilo y publica `{"panes": {"<slot>": {…}}, "waiting": [slot, …]}` solo al cambiar. |
| Comandos | `agents.next-waiting` (enfoca el primero de la cola), `agents.reply <texto> [<slot>\|all]` (`mod-agents` → `shell.send`). |
| `shell.send <slot> <texto>` | Nuevo en `mod-shell`: escribe en la PTY de ese panel (con bracketed paste si está activo). |
| `usage.changed` | `mod-usage` lee `usage-last.json` de cada cuenta de `[modules.usage] accounts` y publica `{"<cuenta>": {"h5": %, "d7": %}}`; la barra de estado gana el segmento `usage`. |

## Tandas

| Tanda | Encargo | Filas | Dueño | Rutas |
|---|---|---|---|---|
| 3a | A-1 hooks y estado | F-2 (datos) | codex | `tools/hooks/` |
| 3a | A-2 `mod-agents` | F-2, F-3, F-4 (comandos) | codex-2 | `modules/mod-agents/` |
| 3a | A-3 `mod-shell`: `TERM_PANE`, `shell.send`, pegado grande a fichero | F-4 (envío), F-13 | codex-3 | `modules/mod-shell/` |
| 3a | A-4 `mod-usage` + segmento `usage` | F-1 | agy | `modules/mod-usage/`, `modules/mod-statusbar/` (segmento) |
| 3a | A-5 notificaciones nativas | F-12 | agy-2 | `crates/term-platform/` (D-Bus en Linux, `UNUserNotificationCenter` en macOS) |
| 3b | B-1 barra lateral con estado de agente (colores `agents.state.*`, %, modelo, rama) | F-2 (vista) | agy | `modules/mod-sidebar/` |
| 3b | B-2 buzón en la barra (no leídos de `./bus` y `orq-msg`) | F-6 | agy-2 | `modules/mod-statusbar/` o módulo propio |
| 3b | B-3 aviso de colisión (dos paneles con la misma ruta en `git status`) | F-9 | codex | `modules/mod-agents/` |
| 3c | Lanzador, `resume` entre cuentas, restauración, enjambre derivado, recolector de worktrees, CI por panel | F-5, F-7, F-8, F-10, F-11, F-14 | por decidir | se diseñan tras 3a: necesitan crear pestañas con entorno propio y guardar sesión, que hoy no existen |

## Decisiones que necesito

1. ¿Apruebas los contratos de arriba?
2. Hooks: ¿solo Claude Code por ahora (codex y agy «sin medir»)?
3. F-11 (restauración) exige guardar sesión, que no existe: ¿entra en la ola 3 o pasa a la 4?
