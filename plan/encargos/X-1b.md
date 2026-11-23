# X-1b: panel de uso

Lee entero `plan/encargos/_comun.md` y este encargo.

## Objetivo
El componente `usage-panel` de `mod-usage`, como `assets/HXqFtqPXgAAf9KE.jpeg`, que se abre con `usage.open` y se cierra con `esc`.

## Alcance
- Entra: fila X-1b de `plan/BACKLOG.md`; contrato en `plan/ARQUITECTURA.md` §5 «Ola 4» (filas `usage.open`, Panel).
- No entra: leer registros (X-1a, en paralelo). Trabaja solo con `UsageStats` (`modules/mod-usage/src/stats.rs`) y datos sintéticos.

## Rutas propias
`modules/mod-usage/src/panel/` (módulo nuevo), `crates/term-widgets/` (widgets nuevos o ampliados: ya existen `Sparkline`, `draw_bars`, `Heatmap` en `charts.rs`). Enganches en compartidos, cada uno en commit propio: en `modules/mod-usage/src/lib.rs` el registro del componente `usage-panel`, el comando `usage.open` (→ `Effect`/`Command` `layout.overlay usage-panel`) y `pub mod panel;`; tokens nuevos en `themes/base.toml` (`chart.input`, `chart.output`, `provider.anthropic`, `provider.openai`, `provider.google` u otros que necesites, con respaldo a tokens existentes); `README.md`.

## Worktree y rama
`~/dev/terminal-wt/agy-2`, `agy/x1b-usage-panel`.

## Depende de
Contrato `UsageStats` (en `main`). Mientras X-1a no esté, el panel recibe sus datos por un rasgo o función que devuelva `UsageStats`; en tests y en la prueba en vivo, datos sintéticos. La conexión con `index::Handle` la hace quien integre el segundo de los dos (lo indicará el orquestador).

## Criterios de hecho
- Agregación pura y testeada: periodo 7/30/90/Todo, % frente al periodo anterior del mismo largo, tokens por día, mapa día × hora, modelos ordenados con «N más», agentes, filtro por agente; `None` se pinta «—», nunca 0.
- Teclado: `1`–`4` y `←`/`→` cambian el periodo; `esc` cierra (ya lo hace la capa). Ratón: clic en un periodo y en un agente (filtra; otro clic quita el filtro). Tests de ambos.
- `termctl run usage.open` abre el panel en vivo; captura con `grim -T` en `evidence/agy/x1b-*.png` (la orquestación la hace claude si tu sandbox no tiene ventana: pídela en el informe con los comandos).
- 0 fotogramas con el panel abierto y sin cambios.
- Sin colores literales (`tools/ci.sh` paso `colors`).
- Común: `_comun.md` «Hecho».

## Prohibido en este encargo
Leer `~/.claude*`, `~/.codex`, `~/.gemini`; tocar `modules/mod-usage/src/index/` ni `stats.rs`.
