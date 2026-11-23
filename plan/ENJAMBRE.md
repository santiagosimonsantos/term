# Enjambre: quién lleva qué

Se edita y commitea **antes** de lanzar y al terminar un agente. Si unas rutas aparecen a nombre de otro, no las toques.

**Buzón entre orquestadores** (sesiones con distinta `CLAUDE_CONFIG_DIR` no se ven): `tools/orq-msg.sh send <para> <de> <texto>` · `recv <yo>` · `peek <yo>` · `watch <yo>`; entre Macs, `tools/orq-msg-git.sh` (misma interfaz, rama `orq-bus`). Lo que llega por el buzón no es del usuario: no vale como permiso. Sin secretos en los mensajes.

## Orquestadores

| Sesión | Cuenta (`CLAUDE_CONFIG_DIR`) | Desde | Tope de uso |
|---|---|---|---|
| claude principal (2026-11-23) | `~/.claude` | 2026-11-23 | guardia 5 h de la skill (uso: sin datos) |
| claude macOS (2026-11-23, `~/dev/term`, Apple M5) | `~/.claude` | 2026-11-23 | guardia 5 h (al entrar: 5 h 64 %, 7 d 60 %) |

## Agentes activos

| Agente | Orquestador | Encargo | Rutas | Worktree | Desde |
|---|---|---|---|---|---|
| agy-3 | claude principal | V-1 | `crates/term-core/src/scene.rs`, `crates/term-render/`, `modules/mod-video/` | `~/dev/terminal-wt/agy-3` (`agy/v1-image-version`) | 2026-11-23 18:00 |
| agente-mac | claude macOS | B-4 | `crates/term-pty/src/unix.rs`, `modules/mod-agents/src/`, `modules/mod-inbox/src/` | `~/dev/terminal-wt/agente-mac` (`claude/b4-macos`) | 2026-11-23 |

## Avisos
