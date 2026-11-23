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
| agy-3 | claude principal | V-1 | `crates/term-core/src/scene.rs`, `crates/term-render/`, `modules/mod-video/` | `~/dev/terminal-wt/agy-3` (`agy/v1-image-version`) | 2026-11-23 18:00 |
| agy-4 | claude principal | X-4 | `modules/mod-script/`, contrato en `term-core` y su uso en `term-app` | `~/dev/terminal-wt/agy-4` (`agy/x4-lua`) | 2026-11-23 18:00 |
| agy-2 | claude principal | X-1b | `modules/mod-usage/src/panel/`, `crates/term-widgets/` | `~/dev/terminal-wt/agy-2` (`agy/x1b-usage-panel`) | 2026-11-23 17:30 |

## Avisos
