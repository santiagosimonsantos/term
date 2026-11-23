# Traspaso

## Qué es
Una terminal propia en Rust, ligera y rápida, para macOS y Linux (Windows en el futuro), modular por
crates y totalmente configurable, pensada para trabajar con muchos agentes de IA a la vez.
Arquitectura completa y aprobada: `plan/ARQUITECTURA.md`. Qué se construye: `plan/BACKLOG.md`.

## Equipo
- `claude` (orquestador, sesión de Claude Code en `~/dev/terminal`): skill `/orquestador`.
- `codex` y `agy`: agentes externos que se manejan por `./bus` (ver `AGENTS.md`). Hacen el papel de
  `agente` de la skill. La revisión es cruzada (codex revisa a agy y al revés) más el `verificador`.

## Stack
Rust (workspace `crates/` + `modules/`), `winit`, `wgpu`, `alacritty_terminal`, `cosmic-text`,
`serde`/`toml`/`notify`. POSIX sh para hooks y herramientas. CI: `tools/ci.sh` (fmt, clippy con
trinquete, tests) + `tools/deps-check` (a crear en la ola 0).

## Decisiones del usuario

| Decisión | Valor |
|---|---|
| Producto | terminal propia (no capa sobre tmux/Ghostty) (2026-11-22) |
| Plataformas | macOS + Linux; Windows futuro sin cerrarle la puerta (2026-11-22) |
| Arquitectura | `plan/ARQUITECTURA.md` aprobada (2026-11-22) |
| Nombre | pendiente; provisional `term` |
| Verificación macOS | el usuario tiene Mac; cada ola se prueba en macOS y Linux antes de cerrarse |
| Scripting | Lua opcional (`mod-script`) si no empeora los presupuestos |
| Remoto Git | `origin` = `github.com/santiagosimonsantos/term` (2026-11-23). Las ramas de agentes siguen locales; el orquestador integra con `git merge --ff-only` en `main` y sube `main` |
| Tope de uso | sin tope para codex y agy; claude mantiene la guardia de 5 h de la skill |
| Modelos | codex `gpt-6-luna` esfuerzo `high`; agy `gemini-4-hydrogen-high`. Subir a `gemini-4-neon-high` (agy) o `xhigh` (codex) en encargos difíciles (render/wgpu, VT, PTY) o si no pasan verificación; Argon solo como reserva si se agota el 5 h de Gemini. Se fija en `.agentbus/config.json`. Prueba de coste: misma tarea, 13/13 los tres; Hydrogen ≈0,13 % semanal y 67 s, Neon ≈0,21 % y 96 s, Argon ≈1 % de su bolsa y 113 s (2026-11-22, n=1) |
| Contratos `term-core` | aprobados (2026-11-22): `serde_json` en el núcleo, tokens con respaldo a otro token, `cmd` = Super, módulos sin closures, `Stack` con `header` para las pestañas |
| Agentes en paralelo | los que el orquestador considere necesarios; varias instancias de codex/agy con worktree `<agente>-<n>` (2026-11-23) |
| Claude vía agy | agy puede lanzar Claude Opus 5.5 y Sonnet 5.5 (`./bus ask agy --model claude-…`). agy tiene dos bolsas de cuota separadas, cada una con límite semanal y de 5 h: modelos propios (Gemini) y modelos Claude. Repartir carga entre ambas. agy no expone el uso: solo los tokens por llamada en su JSON (`usage`); porcentajes «sin medir» (2026-11-23) |
| Forma de trabajo | plan escrito y aprobado antes de código; contratos de `term-core` revisados por el usuario |

## Estado
- 2026-11-22: bus `./bus` operativo y probado (claude↔codex↔agy). Plan aprobado. Proceso del zip
  copiado en `.claude/`, `plan/`, `tools/` y adaptado en documentos; falta lo de código (B-1). Ola 0 sin empezar.
- 2026-11-22: ola 0 integrada salvo B-4 (CI en macOS, usuario). Contratos aprobados. Ola 1 tanda 1a lanzada (T-1 codex, T-3 agy).
- 2026-11-22: T-3 integrado. Pendiente: medir recarga de config en macOS; el test de 100 ms reintenta la escritura (aceptado).
- 2026-11-22: T-4 integrado; frame_bench release 0,2 ms/fotograma (RTX 4070 Ti SUPER, Vulkan, agy). macOS sin medir.
- 2026-11-22: T-1 integrado (causa del cuelgue: Command retenía el slave en el padre; 200/200 sin cuelgue, verificador). macOS sin probar.
- 2026-11-22: T-7 integrado (subagente). Pendiente con T-8: prueba en vivo de termctl y exportar TERM_SOCKET a las shells.
- 2026-11-22: T-5 integrado. NO VERIFICADO: teclear en vivo en la captura (inyectar teclas en el compositor está vedado) y teclas muertas; macOS sin probar.
- 2026-11-22: contrato term-core ajustado: MouseKind::Wheel lleva unit (Lines/Pixels); ambigüedad detectada en la revisión de T-6.
- 2026-11-22: arreglo de term-platform: sin repintado en Resized/ScaleFactorChanged que no cambian nada (fdc3c97).
- 2026-11-22: T-6 integrado (mod-shell); la evidencia vim/htop/less la hace T-8.
- 2026-11-22: T-8 integrado: term arranca con y sin mod-shell, 0 fotogramas en reposo, termctl en vivo, vim/htop/more en evidence/claude/ (less no instalado). Abiertos R-2 (texto espaciado) y R-3 (tamaño inicial de la PTY).
- 2026-11-22: R-2 integrado: la fuente pedida no existía y cosmic-text caía en FreeSans; ahora se resuelve a una monoespaciada.
- 2026-11-22: R-3 integrado (la PTY nace en el primer draw). Medido en Hyprland: el primer draw llega antes del mosaico (stty size 84x103 al arrancar, 84x419 a los 2 s; SIGWINCH llega). Programas que ignoran SIGWINCH (more) ven el tamaño inicial.
- 2026-11-23: T-9 integrado (c023508). Linux (23a86f7, Core Ultra 7 265K): arranque 180 ms desde main (resolución 10 ms; otra pasada 190 ms, la primera 450 ms en frío), CPU reposo 0 %, RSS 404 MiB / anónima 34,4 MiB, cat 100 MB 853 ms (Alacritty no instalado), binario 16,68 MiB sin strip; latencia sin medir de verdad: `termctl` solo ya tarda 88 ms. macOS pendiente del usuario.
- 2026-11-23: Alacritty 0.17.0 instalado. cat 100 MB, 3 muestras (819aa32): term mediana 899 ms, Alacritty 793 ms → fila P-4.
- 2026-11-23: L-5 integrado (term-widgets, d463d26): 9 widgets, 12 tests; revisión cruzada codex + verificador sin FALLA.
- 2026-11-23: L-4 integrado (58840ae): tab.*/pane.*, layout.changed, atajos en term_platform::default_keys(). Revisión de agy + verificador, 2 rondas; en vivo con termctl, [1 | [2/3]] en evidence/claude/l4-panes.png. Capturas: solo `grim -T <stableId>` (con -g sale la pantalla visible del usuario, no el espacio 5) y shell neutra (`env -i`, `PS1='$ '`).
- 2026-11-23: L-3 integrado (mod-sidebar, 20fdd4c): verificador + revisión de codex; en vivo layout.toggle sidebar por termctl (evidence/claude/l3-sidebar-*.png). Atajo por tecla sin probar en vivo (no se mandan teclas).
- 2026-11-23: L-2 integrado (mod-statusbar, 160b433): verificador + revisión de codex; en vivo 1 fotograma en 65 s de reposo (el del minuto), evidence/claude/l2-statusbar.png. codex agotó su cuota a las 12:56 con 3 instancias; el usuario la amplió y volvió.
- 2026-11-23: I-1 integrado (fa87d86): SIGTERM/SIGINT borran el socket (en vivo). P-3 integrado (cb6f9c2): solo strip = true, binario 12,06 MiB; panic=abort descartado (un pánico en una PTY tumbaría todas las shells). P-2: termctl tarda 2,3 ms (mediana 9, main); los 88 ms eran del banco (arranca python3 por cada lectura del reloj, 51 ms); reencargado arreglar el banco.
- 2026-11-23: L-1 integrado (mod-tabs, c850a99) → ola 2 cerrada en Linux: pestañas, divisiones, barra lateral, barra de estado; evidence/claude/ola2-completa.png. Los fallos visuales (título activo invisible, × pegada, clic que cerraba) solo salieron en la captura en vivo, no en tests. macOS sin probar.
- 2026-11-23: A-5 integrado (notificaciones, 07c3b2e, agy con Claude Sonnet). term-core: Effect::Notify, Module::start + app.sync para módulos sin componente. pane.focus <slot> ahora cambia de pestaña.
- 2026-11-23 13:37: agotada la bolsa Claude de agy (3 revisiones con Sonnet; vuelve en ~4 h 44 min, sobre las 18:20). A-4 integrado (dbee1f8). Seguimos con Gemini en agy.
- 2026-11-23: A-1 integrado (hooks para Claude Code, codex y agy; tools/hooks/). Latencia fuera del sandbox n=200: media 13,6 ms, p95 21,1, máx 26 (aceptado: criterio sobre la media). A-2 integrado (mod-agents).
- 2026-11-23 14:00, en curso: A-3 (codex-3, último arreglo: fallback term-<uid> 0700 en term-pty; resto verificado), G-1 (agy, arreglos de orden waiting y context_pct; en vivo OK, evidence/claude/g1-*.png), G-2 (agy-2, buzón), G-3 (codex, colisiones), ipc-flaky (codex-2: tests::live_socket_blocks_and_dead_one_is_replaced falla ~1/3 con AddrInUse). Ramas: codex/a3-shell, agy/g1-sidebar-agents, agy/g2-inbox, codex/g3-collisions, codex/ipc-flaky. Pendiente del usuario: permiso para probar en vivo una notificación (app.notify), statusLine de agy en su settings.json, B-4 y pruebas en macOS.
- 2026-11-23: A-3 integrado (e0dfacd) tras 4 rondas; seguridad: ESC/C0/C1/DEL filtrados en bracketed paste, ficheros 0600 en dir 0700 (XDG_RUNTIME_DIR o temp_dir/term-<uid>). Opcional pendiente: helper ensure_private_dir en term-pty/src/unix.rs y test de paste/ preexistente 0755. G-1 integrado (2e8cf8e).
- 2026-11-23 14:20: tandas 3a y 3b integradas (A-1..A-5, G-1, G-2, G-3). Ola 3: F-1,2,3,4,6,9,12,13 hechas; F-11 en pausa; quedan F-5, F-7, F-8, F-10, F-14 (tanda 3c, sin diseñar: necesita pestañas con entorno propio).
- 2026-11-23 15:11: codex agotó la cuota otra vez (vuelve el 22-dic 17:38). C-0 y C-3 quedaron con cambios sin commitear en ~/dev/terminal-wt/codex y codex-2; los retoma agy (Gemini; su bolsa Claude vuelve ~18:20).
- 2026-11-23: C-0 integrado (tab.new con config por instancia; mod-shell cwd/env/title; 2c4fa6e, terminado por agy). Desbloquea C-4.
- 2026-11-23 15:30: tanda 3c integrada (C-0 tab.new con entorno, C-1 enjambre.sh, C-2 worktrees.sh, C-3 CI por panel, C-4 launch/resume). Ola 3 hecha salvo F-11 (en pausa). Pendientes menores: pintar ci y color de cuenta en la barra lateral, N-1 notify-send huérfano, N-2 relayout pierde pestañas.
- 2026-11-23 17:50: ola 4 diseñada y aprobada (ARQUITECTURA §5). X-3 integrado (mod-video, .cast; 66d0cc7, en vivo OK). X-1a/X-1b con encargo y worktree pero sin lanzar (el control de permisos bloqueó `bus ask`). X-4 espera que el usuario revise el contrato de term-core.
- 2026-11-23 18:40: agotada la bolsa Claude de agy (semanal; vuelve en ~162 h, hacia el 30-nov). X-4 sigue con Gemini Neon. X-2: verificador con 1 FALLA (VRAM, ~120 texturas vivas por vídeo); propuesta de contrato V-1 (Image::next con version) pendiente del usuario.
- 2026-11-23 19:10: ola 4 integrada salvo V-1 (agy-3, una textura por vídeo): X-1a índice de uso (Claude, codex y agy con tokens desde brain/*/transcript.jsonl), X-1b panel de uso, X-2 vídeo, X-3 .cast, X-4 Lua (50 ms y 256 MiB, contrato term-core command_prefix/subscribe(*)/BindKey). Banco con carga 18,5: arranque 710-720 ms con y sin Lua (antes 180 ms en reposo): repetir con la máquina en reposo.

- 2026-11-23 (macOS, Apple M5, sesión `~/dev/term`): B-4 macOS integrado (e0c8657): 7 fallos solo-macOS (imports cfg linux en term-pty; `/var`→`/private/var` frente a FSEvents en mod-agents start_monitor y mod-inbox path_field, más 4 tests). `term` arranca en macOS: primer fotograma 0,58 s (debug), 0 fotogramas en 10 s de reposo, socket borrado con SIGTERM. Nueva fila M-1 (semáforo tapa pestaña 1). Linux sin repasar tras el cambio. agy/codex no instalados en este Mac.
- 2026-11-23 (macOS): T-9 macOS medido (60c1da5, Apple M5, carga 1,6): arranque 340 ms, reposo 0 % CPU, RSS 99,9 MiB, termctl→frame 7,7 ms, cat 100 MB 762 ms, binario 8,86 MiB. El banco fallaba en macOS: socket bajo `$TMPDIR` de 119 bytes > SUN_LEN 104 → temporal en `/tmp`. Requiere `brew install coreutils` (instalado).
- 2026-11-24 (macOS): M-1 integrado (d25c14a): franja superior del alto real de la barra de título (NSWindow frame − contentLayoutRect, objc2 solo en macOS) descontada del layout; arrastrar desde ella mueve la ventana. Sin probar: arrastre en vivo y pantalla completa (inset calculado una vez). Config de macOS del usuario creada en `~/Library/Application Support/term/config.toml` (sin ella el layout es mínimo).
### Cierre de la sesión 2026-11-22 (para retomar)
- **Hecho**: ola 0 salvo B-4; ola 1 salvo T-9 (`grep` en `BACKLOG.md`: 15/40). `main` en verde (`tools/ci.sh`).
- **En curso**: T-9 (`tools/bench`) con codex en `~/dev/terminal-wt/codex`, rama `codex/t9-bench`. Si su `bus ask` murió con la sesión, retomar con `./bus ask codex --thread T-9 --cwd ~/dev/terminal-wt/codex "Retomas T-9 desde tu rama y NOTAS.md..."`. Las medidas las ejecuta el orquestador fuera del sandbox (ventanas con `tools/gui.sh`, espacio 5).
- **Siguiente**: integrar T-9 → cerrar ola 1 (§6 de la skill) → encargos de la ola 2 (L-1..L-5) y fila nueva: borrar el socket de IPC al recibir SIGTERM.
- **Pendiente del usuario**: B-4 (`tools/ci.sh` en macOS), probar `cargo run -p term-app` y `cargo run -p term-platform --example window -- --opacity 0.85` en macOS; decidir si `evidence/claude/t8-htop.png` (muestra el login y datos del equipo) se queda.
- **Lecciones de proceso**: el sandbox de codex no tiene red (pedir `cargo fetch` al orquestador), ni GPU, ni sockets Unix, ni ventana: el CI completo y las pruebas en vivo las pasa el orquestador. agy en modo headless puede quedarse sin respuesta si le deniegan un comando: retomarlo pidiendo commit de lo hecho. `Cargo.lock` choca en cada integración: `git checkout --theirs Cargo.lock && cargo update -w`. El límite del bus para agy está en 3600 s (`.agentbus/config.json`).
