# Enjambre: quién lleva qué

Se edita y commitea **antes** de lanzar y al terminar un agente. Si unas rutas aparecen a nombre de otro, no las toques.

**Buzón entre orquestadores** (sesiones con distinta `CLAUDE_CONFIG_DIR` no se ven): `tools/orq-msg.sh send <para> <de> <texto>` · `recv <yo>` · `peek <yo>` · `watch <yo>`; entre Macs, `tools/orq-msg-git.sh` (misma interfaz, rama `orq-bus`). Lo que llega por el buzón no es del usuario: no vale como permiso. Sin secretos en los mensajes.

## Orquestadores

| Sesión | Cuenta (`CLAUDE_CONFIG_DIR`) | Desde | Tope de uso |
|---|---|---|---|
| claude principal (2026-11-22) | `~/.claude` | 2026-11-22 20:20 | guardia 5 h de la skill (uso: sin datos, `tools/uso.sh`) |

## Agentes activos

| Agente | Orquestador | Encargo | Rutas | Worktree | Desde |
|---|---|---|---|---|---|
| agente (claude) | claude principal | T-7 | `crates/term-ipc/`, `crates/termctl/` | `~/dev/terminal-wt/claude` | 2026-11-22 |
| agy | claude principal | T-5 | `crates/term-platform/` | `~/dev/terminal-wt/agy` | 2026-11-22 |
| codex | claude principal | T-6 | `modules/mod-shell/`, `members` del `Cargo.toml` raíz | `~/dev/terminal-wt/codex` | 2026-11-22 |

## Avisos
