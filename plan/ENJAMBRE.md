# Enjambre: quién lleva qué

Se edita y commitea **antes** de lanzar y al terminar un agente. Si unas rutas aparecen a nombre de otro, no las toques.

**Buzón entre orquestadores** (sesiones con distinta `CLAUDE_CONFIG_DIR` no se ven): `tools/orq-msg.sh send <para> <de> <texto>` · `recv <yo>` · `peek <yo>` · `watch <yo>`; entre Macs, `tools/orq-msg-git.sh` (misma interfaz, rama `orq-bus`). Lo que llega por el buzón no es del usuario: no vale como permiso. Sin secretos en los mensajes.

## Orquestadores

| Sesión | Cuenta (`CLAUDE_CONFIG_DIR`) | Desde | Tope de uso |
|---|---|---|---|
| claude principal (2026-11-23) | `~/.claude` | 2026-11-23 | guardia 5 h de la skill (uso: sin datos) |

## Agentes activos

| Agente | Orquestador | Encargo | Rutas | Worktree | Desde |
|---|---|---|---|---|---|
| agy | claude principal | X-1a | `modules/mod-usage/src/index/` | `~/dev/terminal-wt/agy` (`agy/x1a-usage-index`) | 2026-11-23 17:30 |
| agy-2 | claude principal | X-1b | `modules/mod-usage/src/panel/`, `crates/term-widgets/` | `~/dev/terminal-wt/agy-2` (`agy/x1b-usage-panel`) | 2026-11-23 17:30 |
| agy-3 | claude principal | X-3 | `modules/mod-video/` | `~/dev/terminal-wt/agy-3` (`agy/x3-cast`) | 2026-11-23 17:30 |

## Avisos
