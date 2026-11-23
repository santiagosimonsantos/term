# X-1a: índice de uso para el panel

Lee entero `plan/encargos/_comun.md` y este encargo.

## Objetivo
Un índice en hilo propio que convierte los registros de Claude Code, codex y agy en `UsageStats` (`modules/mod-usage/src/stats.rs`), para que el panel de X-1b solo agregue.

## Alcance
- Entra: fila X-1a de `plan/BACKLOG.md`; contrato en `plan/ARQUITECTURA.md` §5 «Ola 4» (filas `UsageStats`, Fuentes, Índice).
- No entra: el panel, widgets, temas ni el registro de `usage-panel`/`usage.open` (X-1b).

## Rutas propias
`modules/mod-usage/src/index/` (módulo nuevo `index`). Enganches mínimos en compartidos: una línea `pub mod index;` en `modules/mod-usage/src/lib.rs`, en commit propio. `stats.rs` es contrato: no lo cambies; si te falta algo, pregúntalo por el bus.

## Worktree y rama
`~/dev/terminal-wt/agy`, `agy/x1a-usage-index`.

## Depende de
Nada (contrato ya en `main`).

## Diseño pedido
- `index::Sources { claude: Vec<(String /*cuenta*/, PathBuf /*CLAUDE_CONFIG_DIR*/)>, codex: Option<PathBuf>, agy: Option<PathBuf> }` y `index::Index` con `scan(&mut self, &Sources) -> UsageStats` incremental (guarda por fichero el desplazamiento y el estado acumulado; solo lee lo nuevo).
- Hilo: `index::spawn(sources, cache: PathBuf, waker) -> Handle`; `Handle::snapshot() -> UsageStats`; `Handle::wake()` para pedir una pasada. No lee nada hasta el primer `wake()` (el panel lo llama al abrirse) y después solo al pedirlo de nuevo. Caché en `<estado>/usage-index.json` para no releer todo al reabrir.
- Claude: `projects/**/*.jsonl`, líneas con `message.usage` (`input_tokens`, `cache_read_input_tokens` + `cache_creation_input_tokens` → `cached_input`, `output_tokens`), `message.model`, `timestamp`; sin duplicar `message.id`. Sesión = fichero.
- codex: `sessions/**/*.jsonl`, evento `token_count` con `total_token_usage` acumulado → diferencia con el anterior del mismo fichero; modelo de `turn_context`/`session_meta` si existe. Mira 1–2 ficheros reales solo para el formato (sin copiarlos al repo).
- agy: `~/.gemini/antigravity-cli/conversations/` → tiempo y tareas por fichero/mtime; tokens `None`. Sin dependencias nuevas (nada de `rusqlite`). Si encuentras tokens en un formato legible sin dependencias, dilo en el informe.
- Hora local sin dependencias nuevas (`libc::localtime_r` si ya está en el árbol, o lo que haya en el workspace; pregunta antes de añadir crates).

## Criterios de hecho
- Test con ficheros sintéticos de las tres fuentes en un dir temporal → filas esperadas (cubos, totales, deduplicación, diferencia acumulada de codex, huecos > 5 min).
- Test: un fichero que crece entre dos `scan` solo se lee desde el desplazamiento guardado (y se reinicia si el fichero encoge).
- Test: sin `wake()` no se lee ningún fichero.
- Medida en `NOTAS.md` e informe: tiempo de la primera pasada y de una segunda sobre los datos reales de esta máquina (comando y cifra; sin copiar datos).
- Común: `_comun.md` «Hecho».

## Prohibido en este encargo
Copiar registros reales al repo, a `evidence/` o a logs; escribir en `~/.claude*`, `~/.codex` o `~/.gemini`; cambiar `stats.rs` o `term-core`.
