# Común a los encargos (léelo entero; tu encargo lo complementa)

## Agentes externos (codex, agy)
- Te despiertan por `./bus` con tu worktree como directorio de trabajo. Las reglas del bus están en `AGENTS.md`.
- Tu respuesta final es tu informe (ver «Informe final»); llega sola al orquestador.

## Leer con pocos tokens
- Entero solo: este fichero y tu encargo. Lo demás por secciones: `grep -n '^#' <f>` y `sed -n 'a,bp'`.
- Código > 300 líneas: `rg -n '<símbolo>'` y luego ≤ 150 líneas alrededor.
- Salidas recortadas: `tools/ci.sh 2>&1 | tail -8`, `cargo test 2>&1 | tail -20`. Nunca volcar logs enteros.
- Inventarios amplios: subagente `Explore` que devuelva una tabla `fichero:línea`, no ficheros.
- Mantén `NOTAS.md` en la raíz de tu worktree (fuera de git): checklist del encargo → `fichero:línea`, decisiones, pendiente, comandos de prueba. Un relevo empieza por ahí.

## Entorno
- Las pruebas que arrancan tmux van en un servidor propio: `tmux -L at-test …`. Nunca el servidor tmux del usuario ni sus sesiones.
- Las pruebas que leen config de Claude usan un `CLAUDE_CONFIG_DIR` temporal con ficheros sintéticos. Nunca leer ni copiar `~/.claude*/` reales salvo `usage-last.json` y solo para leer.
- Nada de mandar teclas, matar procesos ni borrar worktrees fuera de lo que lanzó tu propia prueba. Procesos: solo por PID.
- Ninguna llamada espera más de 4 min: lo largo con `run_in_background`; esperas con `until <condición>; do sleep 2; done`, nunca `pgrep -f`.
- Sin `git stash`.
- Ventanas gráficas (ejemplos, `term`, visores): siempre con `tools/gui.sh <comando>`, que las manda al espacio 5 de Hyprland, y con `timeout`. Nunca mandes teclas ni pulsaciones a ninguna ventana (`hyprctl` dispatch de teclas, `wtype`, `ydotool`).
- codex no tiene red en su sandbox: si añades una dependencia nueva, escribe el `Cargo.toml` y pide `cargo fetch` al orquestador por el bus (`--type question`); no te quedes bloqueado.

## Antes del PR
`B=$(git merge-base main HEAD)` y comprueba:
1. **Alcance**: `git log --name-only --format='%h %s' $B..HEAD`: solo tus rutas; compartidos en commits propios.
2. **Comentarios**: `git diff $B -- '*.rs' '*.sh' | grep -nE '^\+\s*(//|#)'`: máx. una línea seguida, sin banners ni ids de ticket. Sin trazas ni código muerto.
3. **Tests**: un test por criterio de hecho con lógica (rama, parseo, estado); los triviales no.
4. **Evidencia**: lo visible (barra, panel, notificación) en `evidence/<agente>/` posterior al último cambio de código (salida de `tmux -L at-test capture-pane -p` o captura).
5. **CI**: `tools/ci.sh 2>&1 | tail -8` con `ci: ok`.
5b. **README**: si cambias algo visible para el usuario (comando, atajo, clave de config, segmento, herramienta, limitación que se arregla o aparece), `README.md` lo refleja en un commit propio.
6. **Verificador**: si eres un subagente de Claude, `subagent_type: verificador`. Si eres codex o agy, pide la revisión al orquestador en tu informe; él lanza la revisión cruzada y el verificador.

## Integración por PR
1. Rama `<agente>/<slug>` desde `main`, commits pequeños de tus rutas (`git commit -- <rutas>`).
2. `git merge main` (merge, no rebase) y CI otra vez si lo que entró toca tus ficheros o `tools/`.
3. Con remoto: `git push -u origin <rama>` y `gh pr create --base main --title "<tipo>(<área>): <qué>" --body-file <f>`. Cuerpo en español: qué y por qué, cambio, verificación (CI, tests, evidencia), «No verificado». Sin atribución a Claude.
4. No mezcles. Avisa al orquestador: subagentes con `SendMessage` a `main`; codex y agy en su respuesta final (o `./bus send --to claude`): «<rama> lista: ci: ok en <sha>».
5. Nunca force push, `--admin`, push a `main` ni reescribir lo subido. No comentes en GitHub.

## Hecho (común)
Criterios del encargo cumplidos con test o evidencia; `tools/ci.sh` en `ci: ok`; verificador sin FALLA (NO VERIFICADO explicado); fila de `plan/BACKLOG.md` actualizada.

## Informe final
Tu último mensaje, una sola vez, breve, en español: PR/rama y sha, qué entra, qué no y por qué, verificador, evidencias (rutas), bloqueos que necesiten al usuario. Toda cifra con su fuente; lo no medido, «sin medir».
