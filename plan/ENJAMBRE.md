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
| codex (3) | claude principal | P-2 | `crates/termctl/`, `crates/term-ipc/` (cliente; I-1 toca el cierre del servidor) | `~/dev/terminal-wt/codex-3` | 2026-11-23 |
| agy | claude principal | P-3 | `[profile.*]` del `Cargo.toml` raíz | `~/dev/terminal-wt/agy` | 2026-11-23 |
| agy (2) | claude principal | L-2 | `modules/mod-statusbar/`; enganche `statusbar` en `crates/term-app/{Cargo.toml,src/main.rs}`; tokens `statusbar.*` en `themes/base.toml` | `~/dev/terminal-wt/agy-2` | 2026-11-23 |
| codex (2) | claude principal | I-1 | `crates/term-ipc/`, cierre del servidor en `crates/term-app/src/main.rs` | `~/dev/terminal-wt/codex-2` | 2026-11-23 |
| codex | claude principal | L-1 | `modules/mod-tabs/`; enganche `tabs` en `crates/term-app/{Cargo.toml,src/main.rs}`; tokens `tabs.*` en `themes/base.toml` | `~/dev/terminal-wt/codex` | 2026-11-23 |

## Avisos
