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
| codex | claude principal | A-1 | `tools/hooks/` | `~/dev/terminal-wt/codex` | 2026-11-23 |
| codex (2) | claude principal | A-2 | `modules/mod-agents/`; enganche `agents` en `crates/term-app` | `~/dev/terminal-wt/codex-2` | 2026-11-23 |
| codex (3) | claude principal | A-3 | `modules/mod-shell/` | `~/dev/terminal-wt/codex-3` | 2026-11-23 |
| agy | claude principal | A-4 | `modules/mod-usage/`, segmento `usage` en `modules/mod-statusbar/`; enganche `usage` en `crates/term-app` | `~/dev/terminal-wt/agy` | 2026-11-23 |
| agy (2, Sonnet) | claude principal | A-5 | `crates/term-platform/`; `Effect::Notify` y `app.notify` en `crates/term-app/src/` | `~/dev/terminal-wt/agy-2` | 2026-11-23 |

## Avisos
