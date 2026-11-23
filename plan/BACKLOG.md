# Backlog

Estado: `abierto` · `en curso (<agente>)` · `hecho (sha)`. Avance = filas `hecho` / total (contar con `grep -c`).
Diseño de referencia: `plan/ARQUITECTURA.md` (las secciones se citan como §N).

## Ola 0: base

| Id | Qué | Dueño | Criterio observable | Estado |
|---|---|---|---|---|
| B-0 | Decisiones del usuario | claude | `HANDOFF.md` §Decisiones rellena | hecho (falta solo el nombre) |
| B-1 | Proceso adaptado en código: `./bus ask` con worktree como directorio de trabajo (`--cwd`) y escritura de codex en `.agentbus/` del repo principal; arreglo de `ci.sh` (§13) | claude | `./bus ask codex --cwd ~/dev/terminal-wt/codex ...` crea un fichero en el worktree y contesta por el bus | hecho (df93087) |
| B-2 | Workspace y contratos de `term-core` (§4, §5): `Module`, `Component`, `Scene` (con texto libre, esquinas redondeadas, imágenes, recorte), `Layout` (con capa superpuesta), ratón, `Registry`, comandos, eventos, tokens de tema | claude | `cargo doc -p term-core` y el usuario aprueba los contratos | hecho (fa7b580) |
| B-3 | Guardas de CI: `tools/deps-check` (§4), colores literales fuera de temas (§2.4), código de SO fuera de sus crates (§3) | codex | cada guarda falla con un caso de prueba que la viola y pasa en `main` | hecho (3477604) |
| B-4 | CI en verde en Linux y macOS | claude + usuario | `tools/ci.sh` da `ci: ok` en ambos | macOS hecho (e0c8657, Apple M5, 278 tests; verificador sin FALLA); Linux: repasar `tools/ci.sh` tras mezclar (sin medir) |

## Ola 1: terminal mínima usable

| Id | Qué | Dueño | Criterio observable | Estado |
|---|---|---|---|---|
| T-1 | `term-pty`: lanzar shell, leer/escribir, redimensionar (unix) | codex | test que lanza `sh -c 'echo hola'` y lee `hola`; resize cambia `stty size` | hecho (a53ed46) |
| T-2 | `term-vt`: bytes → rejilla sobre `alacritty_terminal` | codex | tests de reproducción: secuencias grabadas → rejilla esperada | hecho (3d2f2b8) |
| T-3 | `term-config`: config + temas con herencia, valores por defecto, recarga en caliente, errores sin caerse | agy | test de herencia y de tema incompleto; recarga < 100 ms medida | hecho (13f33be) |
| T-4 | `term-render`: `Scene` → píxeles con `wgpu`, atlas de glifos (`cosmic-text`), rectángulos | agy | captura fuera de pantalla comparada con imagen de referencia | hecho (75bba65) |
| T-5 | `term-platform`: ventana, teclado, IME, portapapeles, DPI, transparencia y desenfoque (macOS y Linux) | agy | evidencia de ventana en ambos SO, con `opacity` 1.0 y 0.85, texto nítido en ambas | hecho (13a8d9c) |
| T-6 | `mod-shell`: panel de terminal (scroll, selección, copiar/pegar, cursor) | codex | `vim`, `htop` y `less` se ven bien (evidencia) | hecho (9b28a92; evidencia evidence/claude/t8-*.png) |
| T-7 | `term-ipc` + `termctl`: canal de control con los comandos del registro | agente (claude) | `termctl run theme.set papel` cambia el tema en marcha | hecho (dae0ad2) |
| T-8 | `term-app`: composición, features por módulo, bucle con daño | claude | binario arranca con y sin `mod-shell` | hecho (3d50bfb) |
| T-9 | `tools/bench`: presupuestos de §9 | codex | informe con las 6 medidas en Linux y macOS | Linux hecho (`evidence/codex/bench/2026-11-23-linux.md`, 23a86f7); macOS hecho (`evidence/codex/bench/2026-11-23-macos.md`, 60c1da5, Apple M5, carga 1,6-1,7: arranque 340 ms, CPU reposo 0 %, RSS 99,9 MiB, termctl→frame 7,7 ms, cat 100 MB 762 ms (Alacritty sin medir), binario 8,86 MiB) |
| R-1 | Tests de `term-render` sin GPU: un dispositivo compartido y serializado | agente (claude) | `cargo test -p term-render` 5 veces en el sandbox de codex sin `SIGSEGV` | hecho (fd6f390) |
| R-2 | `term-render`: la celda medida es más ancha que el avance de los glifos (texto espaciado en `term`) | agy | rejilla de prueba: ancho de celda = avance del glifo monoespaciado de la fuente; captura sin huecos | hecho (607d5f1; evidence/claude/r2-vim.png) |
| R-3 | `mod-shell`: la PTY nace con 80x24 y los programas que leen el tamaño al arrancar lo ven mal | codex | el primer `stty size` dentro del panel ya da el tamaño del área | hecho (979b182) |
| P-1 | Arranque < 50 ms (§9): perfilar desde `main` hasta el primer fotograma (wgpu, fuentes, PTY) y recortar | sin asignar | `tools/bench/run.sh` da < 50 ms en Linux (hoy 180 ms, `evidence/codex/bench/2026-11-23-linux.md`) | abierto |
| P-2 | `termctl` rápido para poder medir el retardo (hoy `termctl list` tarda 88 ms) | codex | base `termctl list` < 5 ms en el informe del banco y fila de retardo con cifra útil | hecho (827ed80): termctl ya tardaba 2,3 ms; los 88 ms eran del banco (python3 por lectura de reloj); ahora termctl list 1,3 ms y termctl→frame 3,7 ms |
| P-3 | Perfil release con `strip` (y `lto` si no alarga demasiado el CI) | agy | binario con todos los módulos < 15 MB en el informe (hoy 16,68 MiB sin strip) | hecho (cb6f9c2; 12,06 MiB, evidence/agy/p3-perfil.md) |
| P-4 | `cat` de 100 MB no más lento que Alacritty (§9) | sin asignar | mediana de 3 en el banco ≤ Alacritty (2026-11-23, 819aa32: term 899 ms, Alacritty 793 ms; muestras 899/813/915 y 737/793/838) | abierto |
| N-1 | `notify-send` queda huérfano al cerrar `term` (visto en vivo 2026-11-23): matar los pendientes al soltar el notificador | sin asignar | cerrar `term` con una notificación abierta no deja procesos `notify-send` | abierto |
| N-2 | Cambiar `[layout]` en caliente pierde las pestañas extra creadas con `tab.new` (relayout solo reutiliza las del layout base; visto en la revisión de C-0) | sin asignar | recargar con otro layout conserva las pestañas abiertas y su entorno | abierto |
| M-1 | macOS: los botones de ventana (semáforo) tapan la primera pestaña o la cabecera de la barra lateral (visto en vivo 2026-11-23, Apple M5) | claude (subagente) | en macOS ningún componente queda bajo los botones, con y sin barra lateral | hecho (d25c14a; evidence/claude/m1-*.png; en pantalla completa la franja no se recalcula: sin medir) |
| Z-1 | Tamaño de letra en caliente: `font.size` + atajos de zoom + los paneles abiertos se ajustan (`font.changed`) | agy | `ctrl+=` agranda la letra y `stty size` de una shell abierta cambia sin reiniciar | hecho (ba5aa3a; en vivo stty 39x102 → 28x70 → 39x102; sin revisión cruzada: codex sin cuota) |

## Ola 2: disposición y barras

| Id | Qué | Dueño | Criterio observable | Estado |
|---|---|---|---|---|
| L-1 | `mod-tabs`: tira de pestañas en la cabecera del `Stack` (tanda 2b) | codex | 3 pestañas visibles; clic cambia y cierra; `hide_single` | hecho (c850a99) |
| L-2 | `mod-statusbar`: segmentos `title`, `tabs`, `clock` configurables (tanda 2b) | agy | barra con tokens propios en el tema; CPU en reposo sigue en 0 % | hecho (160b433) |
| L-3 | `mod-sidebar`: lista de pestañas y paneles (tanda 2b) | agy | `layout.toggle sidebar` por tecla y por `termctl`; clic enfoca el panel | hecho (20fdd4c) |
| L-4 | Árbol de paneles en `term-app`: `tab.*`, `pane.*`, evento `layout.changed`, atajos por defecto; `mod-shell` publica `pane.title`/`pane.exited` (tanda 2a) | codex | crear/cerrar/mover pestañas y divisiones con teclas y `termctl`; atajo nuevo en `config.toml` sin reiniciar | hecho (58840ae) |
| L-5 | `term-widgets`: tarjeta, número grande, sparkline, barras, mapa de calor, tabla, lista, botón/pestaña, insignia (tanda 2a) | agy | un test de `Scene` por widget; se ven en L-2/L-3 | hecho (d463d26) |
| I-1 | Borrar el socket de control al recibir SIGTERM/SIGINT (tanda 2b) | codex | `kill -TERM` → el socket desaparece | hecho (fa87d86) |

## Ola 3: agentes

| Id | Qué | Criterio observable | Estado |
|---|---|---|---|
| F-1 | Uso por cuenta siempre visible | % 5 h y 7 d de cada `CLAUDE_CONFIG_DIR` con `usage-last.json`; color al umbral; aviso al tope | hecho (dbee1f8; mod-usage + segmento usage, evidence/claude/a4-usage.png) |
| F-2 | Estado por panel desde hooks | un script de hooks escribe `<estado>/<pane>.json` (`~/.local/state/term/` o `~/Library/Application Support/term/`): cuenta, modelo, esfuerzo, % contexto, cwd/rama, estado; la barra lateral lo pinta | hecho (A-1 hooks Claude/codex/agy; A-2 mod-agents 2329572; G-1 barra lateral a05dc52, evidence/claude/g1-sidebar-agentes.png) |
| F-3 | Saltar al panel que te necesita | cola de paneles esperando; una tecla va al siguiente | hecho (2329572; agents.next-waiting en mod-agents) |
| F-4 | Respuestas rápidas | tecla/menú manda «sigue», «dale», «para»… a un panel o a todos los que esperan | hecho (A-2 agents.reply 2329572 + A-3 shell.send --submit e0dfacd; texto filtrado de ESC/C0/C1 en bracketed paste) |
| F-5 | Lanzador único | `nuevo <cuenta> <repo> <rama>`: worktree + panel con nombre + agente con su config; color por cuenta | hecho (C-4 89bc982: agents.launch crea/reutiliza worktree y abre claude con su CLAUDE_CONFIG_DIR; evidence/claude/c4-launch.*). Color por cuenta: pendiente |
| F-6 | Buzón en la barra | no leídos por destinatario (`orq-msg`, `./bus`); panel para leer | hecho (G-2 mod-inbox 8b6324a; segmento ✉ por agente con cursor raíz; evidence/claude/g2-inbox.png) |
| F-7 | Registro de enjambre derivado | tabla agente / rutas / worktree desde paneles vivos; borrador para `ENJAMBRE.md` | hecho (C-1 tools/enjambre.sh, 4a210fa) |
| F-8 | Recolector de worktrees | estado (mezclado, prunable, sin agente, sucio); borrado en lote solo con confirmación | hecho (C-2 tools/worktrees.sh, 42cfac1; --prune solo con «si», recomprueba antes de borrar, aborta si no puede leer los paneles) |
| F-9 | Aviso de colisión | dos paneles editan la misma ruta → aviso | hecho (G-3, mod-agents: git status por repo cada 3 s con ≥2 paneles; collisions en agents.state + Notify) |
| F-10 | `resume` entre cuentas | buscar sesiones y reanudar con la cuenta correcta | hecho (C-4 89bc982: agents.resume abre claude --resume en la cuenta) |
| F-11 | Restauración selectiva | restaurar solo paneles con agente vivo | en pausa (usuario, 2026-11-23) |
| F-12 | Notificación nativa con contexto | «<agente> terminó / CI rojo»; clic → panel | hecho en Linux (07c3b2e; notify-send, clic → panel). macOS: se muestra pero el clic no vuelve (osascript; UNUserNotificationCenter exige app firmada). En vivo: sin probar (pendiente de permiso del usuario) |
| F-13 | Pegado grande a fichero | pegados largos → fichero temporal y se manda la ruta | hecho (e0dfacd; pegado grande a fichero privado 0600 en dir 0700) |
| F-14 | CI por panel | estado de CI de la rama del panel | hecho (C-3 efebbaf: result.json con dirty; ci por panel en agents.state, stale por HEAD/ref/dirty). Pintarlo en la barra lateral: pendiente. Opcional: reconciliar watches solo si cambian los repos (vigila todo .git) |

## Ola 4: extras

| Id | Qué | Dueño | Criterio observable | Estado |
|---|---|---|---|---|
| X-1a | `mod-usage`: índice de uso (`UsageStats`) desde Claude Code, codex y agy | agy | test con ficheros de ejemplo de las tres fuentes da las filas esperadas; leer solo lo nuevo de un fichero que crece; 0 lecturas en reposo | hecho (71fd5c1) |
| X-1b | `mod-usage`: panel `usage-panel` como `assets/HXqFtqPXgAAf9KE.jpeg` en capa superpuesta, pestaña o zona | agy | `termctl run usage.open` lo abre; `esc` lo cierra; filtros 7/30/90/Todo con ratón y teclado; captura en vivo | hecho (e5e1a08; verificador 4 pasadas; en vivo con datos reales OK, sin fuentes en evidence/claude/x1b-usage-empty.png; a 414 px de ancho los botones de periodo se recortan) |
| X-2 | `mod-video`: reproductor con `ffmpeg` en proceso aparte; play/pausa, fotograma a fotograma, velocidad | agy | `termctl run video.open <f>.webm` | hecho (ec33c34; verificador 2 pasadas, en vivo evidence/claude/x2-video-*.png; VRAM → V-1) |
| V-1 | Una textura por vídeo: `Image::next` mantiene el `id` y sube `version`; `term-render` reescribe la textura existente; `mod-video` lo usa | agy | test en `term-render`: 300 fotogramas con el mismo `id` dejan 1 entrada en caché; en vivo, memoria de GPU estable tras 1 min de vídeo | abierto |
| X-3 | Grabaciones asciinema `.cast` reproducidas por `term-vt` (`mod-video`, componente `cast`) | agy | `termctl run cast.open x.cast`; la rejilla final es igual a la de pasar los mismos bytes de golpe | hecho (66d0cc7; verificador 9 OK, en vivo evidence/claude/x3-cast.png; sin revisión cruzada: codex sin cuota) |
| X-4 | `mod-script`: Lua (`mlua`); contrato de `term-core` aprobado (ARQUITECTURA §5, ola 4) | agy | comando definido en Lua funciona; presupuestos §9 iguales con y sin el módulo | hecho (67616dc; binario release +607 808 B con `script`; `tools/bench` y verificador pendientes del orquestador) |
