# Arquitectura (borrador para aprobar)

Estado: **aprobado** (2026-11-22). Los contratos de `term-core` se cierran en la ola 0 y el usuario los revisa.
Nombre provisional del proyecto: `term` (crates `term-*`); se renombra al decidir el nombre.

## 1. Objetivo

Una terminal propia, **ligera y rápida**, que se adapte del todo al flujo de trabajo del usuario
(muchos agentes de IA en paralelo) y en la que se pueda añadir o quitar cualquier pieza: barra
lateral, barra de estado, panel de agentes, reproductor de vídeo…

## 2. Principios

1. **Todo es un módulo.** La shell también. El núcleo no sabe qué es una barra lateral ni una shell.
2. **Un crate, una responsabilidad.** Ningún crate mezcla lógicas: lo que toca la GPU no sabe de
   la PTY; lo que habla con el sistema operativo no sabe de temas; los módulos no se conocen entre sí.
3. **Dos niveles de quitar y poner.**
   - *Al compilar*: cada módulo es una feature de cargo. Lo que no se compila no pesa nada.
   - *En marcha*: la disposición sale de la configuración, y cualquier componente se muestra u
     oculta con un comando (tecla, `termctl` o script).
4. **Nada visual cableado en el código.** Colores, fuentes y espaciados salen del tema. Un
   componente pide «`sidebar.bg`», nunca `#1e1e2e` (lo comprueba el CI).
5. **Todo lo que se hace con el teclado se puede hacer por script** (canal de control).
6. **El rendimiento se mide, no se promete**: presupuestos con banco de pruebas en CI (§9).
7. **Multiplataforma por fronteras**: el código específico de cada SO vive solo en dos crates
   (`term-pty` y `term-platform`); el resto es Rust portable.

## 3. Plataformas

| | macOS | Linux | Windows (futuro) |
|---|---|---|---|
| Ventana / teclado | `winit` | `winit` (Wayland y X11) | `winit` |
| GPU (`wgpu`) | Metal | Vulkan, GL de respaldo | DX12 / Vulkan |
| PTY | `openpty` / `forkpty` | igual | ConPTY (solo `term-pty/src/windows.rs`) |
| Canal de control | socket Unix | socket Unix | named pipe (solo `term-ipc`) |
| Integración SO | menú, notificaciones, portapapeles | portapapeles, notificaciones D-Bus | — |

Regla para no cerrar la puerta a Windows: nada de `std::os::unix`, `libc` ni rutas POSIX fuera de
`term-pty`, `term-ipc` y `term-platform` (lo comprueba el CI con `grep`).

## 4. Crates

```
crates/
  term-core        contratos: geometría, eventos, comandos, Component, Module, Scene, Layout, tokens de tema
  term-config      lee y valida config.toml y temas, valores por defecto, recarga en caliente
  term-pty         lanza la shell, lee/escribe, redimensiona (unix ahora, windows después)
  term-vt          emulación VT sobre `alacritty_terminal`: bytes -> rejilla de celdas
  term-render      wgpu: Scene -> píxeles; atlas de glifos, imágenes, rectángulos
  term-platform    ventana, entrada, portapapeles, integración con el SO (winit)
  term-ipc         canal de control (servidor) y protocolo JSON
  term-app         binario `term`: compone todo; features = módulos
  term-widgets     piezas de interfaz sobre Scene: tarjeta, número grande, sparkline, barras,
                   mapa de calor, tabla, lista, botón/pestaña, insignia; sin estado global ni GPU
  termctl          binario de control por línea de órdenes
modules/
  mod-shell        panel de terminal (usa term-pty + term-vt)
  mod-tabs         pestañas
  mod-statusbar    barra de estado
  mod-sidebar      barra lateral (lista de paneles/agentes)
  mod-agents       estado de agentes desde hooks, cola de «te necesita», respuestas rápidas
  mod-usage        uso por cuenta y panel de uso
  mod-video        reproductor (ffmpeg en proceso aparte) y grabaciones asciinema
  mod-script       scripting Lua (mlua): comandos, eventos y atajos programables
```

### Reglas de dependencia (las comprueba `tools/deps-check`)

```
term-app ──> todos
mod-*    ──> term-core, term-widgets (+ sus librerías propias: mod-shell -> term-pty, term-vt; mod-video -> term-vt)
term-widgets, term-render, term-platform, term-config, term-ipc ──> term-core
term-core ──> nada nuestro
```

- Un `mod-*` **nunca** depende de otro `mod-*`, ni de `term-render`, `term-platform` o `winit`/`wgpu`.
- Los módulos se hablan solo por **comandos y eventos** del núcleo (p. ej. `mod-sidebar` escucha
  `pane.opened` y `agents.state`; no importa `mod-agents`).
- Solo `term-app` conoce la lista completa de módulos.

## 5. Modelo de módulos

Contratos de `term-core` (orientativos; se cierran en la ola 0):

```rust
pub trait Module {
    fn name(&self) -> &'static str;
    fn register(&mut self, reg: &mut Registry);   // tipos de componente, comandos, atajos por defecto, sección de config
}

pub trait Component {
    fn on_event(&mut self, ev: &Event, cx: &mut Ctx) -> Handled;
    fn draw(&mut self, area: Rect, scene: &mut Scene, theme: &Theme);
    fn damaged(&self) -> bool;                     // solo se repinta lo que cambió
}
```

- **`Scene`**: lista de primitivas (rejilla de celdas, texto, rectángulo, borde, imagen/textura).
  Los componentes dibujan en `Scene`; solo `term-render` la convierte en GPU. Así un módulo no
  toca la GPU y se puede testear sin ventana. **No es solo rejilla**: desde la ola 0 la `Scene`
  admite texto libre en píxeles con tamaño, peso y familia propios (números grandes, títulos),
  rectángulos con esquinas redondeadas y transparencia, líneas, imágenes/iconos y recorte por
  zona. Con eso caben paneles como el de uso de la captura de referencia (`assets/HXqFtqPXgAAf9KE.jpeg`).
- **Layout**: árbol de `Split` (horizontal/vertical, proporciones) / `Stack` (pestañas) / `Slot`
  (instancia de componente), con zonas fijas opcionales (`left`, `right`, `top`, `bottom`) y una
  **capa superpuesta** (`overlay`) para paneles a pantalla completa o flotantes que se cierran con
  `esc` (panel de uso, buscador de comandos, visor de vídeo). Un componente puede vivir en cualquier
  zona: el mismo panel de uso sirve a pantalla completa, como pestaña o como barra inferior.
- **Ratón**: clic, rueda y paso del puntero llegan al componente bajo el cursor (prueba de impacto
  por zona en el núcleo), para pestañas, filtros y filas clicables.
- **Datos de los módulos**: cada módulo lee sus fuentes en su propio hilo y solo marca daño al
  cambiar; dibujar nunca lee disco ni red.
- **Comandos** con espacio de nombres: `layout.toggle sidebar`, `shell.new`, `pane.focus next`,
  `theme.set nord`. Atajos de teclado, `termctl` y scripts usan los mismos comandos.
- **Eventos** del núcleo y de módulos (`pane.opened`, `pane.output`, `agents.state`…) en un bus
  interno; cualquier módulo puede escuchar.
- Módulos externos sin compilar: cualquier programa TUI corre en un panel de shell, y cualquier
  proceso puede manejar la terminal por el canal de control.

### Disposición: comandos y eventos (ola 2)

El árbol de paneles es de `term-app`; los módulos lo cambian solo con comandos y lo leen solo por el evento `layout.changed`.

| Comando (`term-app`) | Efecto |
|---|---|
| `tab.new [componente]` | pestaña nueva en el `Stack` central (por defecto, el componente de `center`) |
| `tab.close` · `tab.next` · `tab.prev` · `tab.select <n>` · `tab.move <left\|right>` | cerrar, cambiar y reordenar pestañas (`n` desde 1) |
| `pane.split <right\|down> [componente]` | divide el panel con foco |
| `pane.close` | cierra el panel con foco; la pestaña sin paneles se cierra; sin pestañas, la app sale |
| `pane.focus <next\|prev\|left\|right\|up\|down\|<slot>>` | mueve el foco |

| Evento | Quién lo publica | Carga |
|---|---|---|
| `pane.title` | el componente (p. ej. `mod-shell`, título OSC 0/2) | `{"slot": n, "title": "…"}` |
| `pane.exited` | el componente cuyo proceso terminó | `{"slot": n}`; la app cierra el panel |
| `layout.changed` | `term-app`, tras cualquier cambio de pestañas, paneles, foco, título o zonas | `{"tabs": [{"active": bool, "title": "…", "panes": [{"slot": n, "kind": "shell", "title": "…", "focused": bool}]}], "zones": [{"name": "sidebar", "visible": bool}]}` |

- La cabecera de pestañas es el `Header` del `Stack` central: la app la crea si algún módulo registra el componente `tabs`.
- El título de una pestaña es el del panel con foco dentro de ella.
- `app.sync` (`term-app` → componente suscrito): se envía solo al componente cuyo `Waker` despertó, para que publique lo que su hilo encoló (p. ej. `pane.title` desde el lector de la PTY, que no tiene `Ctx`). En reposo no se envía.
- Atajos por defecto: `term_platform::default_keys()` (lo específico de cada SO vive en `term-platform`).

### Agentes: estado, uso y avisos (ola 3, aprobado 2026-11-23)

| Pieza | Contrato |
|---|---|
| Identidad del panel | `mod-shell` exporta a cada shell `TERM_PANE=<slot>` y `TERM_SOCKET`. |
| Estado por panel | `tools/hooks/term-hook.sh` (POSIX sh), enganchado a Claude Code, codex y agy, escribe de forma atómica (`tmp` + `mv`) `<estado>/panes/<TERM_PANE>.json`: `{"pane", "agent": "claude\|codex\|agy", "account", "model", "effort", "context_pct", "cwd", "branch", "state": "working\|waiting\|error\|done", "since"}` (`since` = segundos Unix, entero; cambia solo al cambiar `state`). Campo sin fuente → ausente, nunca inventado. `<estado>` = `~/.local/state/term/` (Linux) o `~/Library/Application Support/term/` (macOS). |
| `agents.state` | `mod-agents` vigila `<estado>/panes/` en su hilo y publica `{"panes": {"<slot>": {…}}, "waiting": [slot, …], "collisions": [{"path", "slots": [slot, …]}]}` solo al cambiar (cola por `since`). Colisión = misma ruta modificada (`git status`) en dos paneles del mismo repositorio; cada colisión nueva emite un `Effect::Notify`. |
| Comandos de `mod-agents` | `agents.next-waiting` (→ `pane.focus <slot>`, que cambia de pestaña); `agents.reply <slot\|all> <texto>` (→ `shell.send --submit`; `all` = los paneles en `waiting`). |
| `shell.send [--submit] <slot> <texto>` | `mod-shell`: pega en la PTY de ese panel (bracketed paste si está activo, sin ESC ni C0 salvo `\n`/`\t`); `--submit` añade `\r`. |
| `usage.changed` | `mod-usage` lee `usage-last.json` de cada cuenta de `[modules.usage] accounts = { <nombre> = "<CLAUDE_CONFIG_DIR>" }` y publica `{"<nombre>": {"h5": %, "d7": %, "level": "ok\|warn\|over"} \| null}` solo al cambiar (`null` = sin datos). Umbrales en `[modules.usage]` (`warn = 80`, `over = 95` por defecto); la barra de estado gana el segmento `usage` y solo pinta `level`. |
| `Effect::Notify { title, body, slot }` | Cualquier módulo; `term-platform` muestra la notificación nativa y el clic ejecuta `pane.focus <slot>`. |
| Módulos sin componente | `Module::start(config, cx)` al arrancar y tras cada recarga, con `[modules.<nombre>]`; despertar `cx.waker()` desde un hilo del módulo le manda `app.sync` por `on_bus` si se suscribió. |

### Pestañas con entorno propio y CI por panel (ola 3, tanda 3c, aprobado 2026-11-23)

| Pieza | Contrato |
|---|---|
| `tab.new [<componente>] [<json>]` | El objeto JSON se fusiona (claves de primer nivel) sobre `[modules.<módulo>]` solo para esa instancia. Desde módulos: `Command::new("tab.new", ["shell", json])`. |
| Config por instancia de `shell` | `program`, `args`, `cwd`, `env` (mapa que se añade al entorno), `title` (título inicial hasta que llegue uno por OSC). |
| `target/ci/result.json` | `tools/ci.sh` lo escribe al terminar: `{"sha", "dirty": bool, "ok": bool, "failed": "<paso>"\|null, "ts"}` (segundos Unix; `dirty` = había cambios sin commitear). |
| Campo `ci` en `agents.state` | `mod-agents` lo añade a cada panel con `cwd` si existe `<toplevel>/target/ci/result.json` y su `sha` es el `HEAD` de ese worktree: `{"ok", "failed", "ts"}`; si el `sha` no coincide con `HEAD` o `dirty` es cierto, `"stale": true`. Se recalcula al cambiar `result.json` o `HEAD`/la ref de la rama del worktree. |
| `agents.launch <cuenta> <repo> <rama>` · `agents.resume <cuenta>` | `mod-agents`: crea (o reutiliza) el worktree `<repo>-wt/<rama>` y abre `tab.new shell {cwd, env: {CLAUDE_CONFIG_DIR}, program: "claude"[, args: ["--resume"]], title}`. Cuentas en `[modules.agents] accounts = { <nombre> = "<CLAUDE_CONFIG_DIR>" }`. |

### Tamaño de letra en caliente (2026-11-23)

| Pieza | Contrato |
|---|---|
| `font.size <n\|+n\|-n\|reset>` | Comando de `term-app`: fija el tamaño, lo sube o baja, o vuelve al de `config.toml`. Límites 6–72. No escribe en `config.toml`. |
| Atajos por defecto | `term_platform::default_keys()`: `ctrl+=`/`ctrl+-`/`ctrl+0` en Linux, `cmd+=`/`cmd+-`/`cmd+0` en macOS → `font.size +1`, `-1`, `reset`. |
| `font.changed` | Tras cambiar el tamaño (comando o recarga de config) `term-app` recalcula la celda, actualiza el render y publica `{"cell_width", "cell_height"}`; `mod-shell` lo escucha y redimensiona sus PTY (SIGWINCH) con la celda nueva. |

### Ola 4: panel de uso, grabaciones, vídeo y Lua (aprobado 2026-11-23)

| Pieza | Contrato |
|---|---|
| `usage.open` | `mod-usage` registra el componente `usage-panel`; `usage.open` = `layout.overlay usage-panel` (`esc` lo cierra). Vale también como pestaña (`tab.new usage-panel`) o zona. |
| `UsageStats` | `modules/mod-usage/src/stats.rs` (fijado por claude): filas por hora local × agente × modelo con entrada, caché, salida (`None` = sin fuente), turnos, tareas (sesiones que empiezan) y segundos de agente (huecos > 5 min no cuentan). El índice las produce; el panel solo las agrega. |
| Fuentes | Claude Code: `<CLAUDE_CONFIG_DIR>/projects/**/*.jsonl`, `message.usage`, sin duplicar `message.id`, por cuenta de `[modules.usage] accounts`. codex: `~/.codex/sessions/**/*.jsonl`, evento `token_count` (`total_token_usage` acumulado → diferencia). agy: tiempo y tareas desde `~/.gemini/antigravity-cli/conversations/`; tokens «—» hasta que se confirme una fuente sin dependencia nueva (decisión 2026-11-23: sin `rusqlite` por ahora). |
| Índice | Hilo propio, lectura incremental por desplazamiento de fichero, caché en `<estado>/usage-index.json`. Solo trabaja con el panel abierto o al cambiar ficheros: 0 % CPU en reposo, sin coste en el arranque. |
| Panel | Como `assets/HXqFtqPXgAAf9KE.jpeg`: 4 tarjetas con minigráfica y % frente al periodo anterior; tokens por día (entrada arriba, salida abajo); mapa día × hora; modelos con barra por proveedor; agentes (clic filtra). Filtros 7/30/90/Todo con clic, `1`–`4` y `←`/`→`. Colores por tokens (`chart.input`, `chart.output`, `provider.*`). |
| `mod-video` | Módulo nuevo con dos componentes: `cast` y `video`. `[modules.video] enabled = false` por defecto. |
| `cast.open <f>` | Pestaña con la grabación `.cast` v2/v3: eventos `o` a `term-vt` con su reloj, `r` redimensiona. `space` pausa, `←`/`→` ±5 s (saltar = reconstruir a toda velocidad), `+`/`-` velocidad 0,25×–4×. En pausa, 0 fotogramas. Solo reproduce; grabar queda fuera. |
| `video.open [--overlay] <f>` | `ffmpeg -ss <t> -i f -vf scale=W:H,fps=N -f rawvideo -pix_fmt rgba -` en proceso aparte (duración y fps por `ffprobe`); fotogramas como `Prim::Image`. `space`, `.` (un fotograma en pausa), `,`/`←`/`→` relanzan con `-ss`, velocidad 0,25×–4× saltando fotogramas. En pausa no se lee la tubería. Sin audio. Sin `ffmpeg`, el panel lo dice. |
| `Image::next` (V-1, aprobado por el usuario 2026-11-23) | `Image` gana `version: u32`; `Image::next(&self, w, h, rgba) -> Option<Image>` conserva el `id` y sube la versión. `term-render`: un `id` en caché con otra `version` reescribe su textura (la recrea si cambia el tamaño). Para imágenes que cambian a menudo (vídeo). |
| `mod-script` | `mlua` (Lua 5.4 vendido) con `~/.config/term/init.lua`, recargado al cambiar. API: `term.command(nombre, ayuda, fn(args))` → comando `lua.<nombre>`; `term.on(evento, fn(carga))`; `term.run("cmd args")`; `term.key(acorde, "cmd")`; `term.notify(título, cuerpo)`. Librería estándar completa. Cada llamada a Lua corta a los 50 ms (gancho por instrucciones). |
| `term-core` para Lua (aprobado por el usuario 2026-11-23) | `ModuleRegistry::command_prefix("lua.")`: un comando sin dueño exacto que empieza por un prefijo registrado va a ese módulo. `ModuleRegistry::subscribe("*")`: recibe todos los eventos del bus. `Effect::BindKey(KeyChord, Command)`: atajo en tiempo de ejecución; `[keys]` de `config.toml` gana; se borran al recargar la config y el módulo los vuelve a pedir en `start`. |

## 6. Configuración y temas

Ficheros en `~/.config/term/` (Linux) y `~/Library/Application Support/term/` o `~/.config/term/` (macOS):

```toml
# config.toml
theme = "nocturno"                 # o { light = "papel", dark = "nocturno" } siguiendo al SO
font = { family = "JetBrains Mono", size = 13.5, line_height = 1.15 }
window = { padding = 8, opacity = 0.97, blur = true, decorations = "minimal" }
cursor = { style = "block", blink = false }

[layout]
left   = { component = "sidebar", width = 260, visible = true }
bottom = { component = "statusbar", visible = true }
center = "tabs(shell)"

[keys]
"cmd+b"       = "layout.toggle sidebar"
"cmd+d"       = "pane.split right"
"cmd+shift+a" = "agents.next-waiting"

[modules.video]
enabled = false
```

```toml
# themes/nocturno.toml — tokens semánticos
extends = "base"

[terminal]
background = "#0d0d0f"
foreground = "#d6d6d6"
cursor     = "#f5a97f"
selection  = "#2a2f3a"
ansi   = ["#1a1a1a", "#e06c75", "#98c379", "#e5c07b", "#61afef", "#c678dd", "#56b6c2", "#abb2bf"]
bright = ["#5c6370", "#ff7b86", "#b5e890", "#ffd68a", "#82c4ff", "#de9bff", "#7fd6e0", "#ffffff"]

[ui]
sidebar = { bg = "#111114", fg = "#c8c8c8" }
border  = { focus = "#f5a97f", idle = "#26262b" }
tab     = { active = "#1c1c21", idle = "#111114" }

[agents]
state = { working = "#61afef", waiting = "#e5c07b", error = "#e06c75", done = "#98c379" }
```

- **Transparencia**: `window.opacity` afecta solo al fondo (el texto queda siempre opaco y nítido);
  cada zona puede tener su propia opacidad en el tema (p. ej. `sidebar = { bg = "#111114", opacity = 0.85 }`);
  `window.blur` difumina lo que hay detrás. Se cambia en marcha con `window.opacity 0.9` / `window.blur toggle`.
  macOS: ventana transparente + desenfoque del sistema. Linux: transparencia en Wayland y en X11 con
  compositor; el desenfoque depende del compositor (KDE, Hyprland…) y, si no lo hay, se degrada a
  transparencia sin desenfoque. Toda la transparencia la resuelve `term-platform` + `term-render`.
- **Recarga en caliente**: guardar el fichero aplica el cambio sin reiniciar (objetivo < 100 ms).
- Un tema puede **heredar** de otro (`extends = "nocturno"`) y cambiar solo unos tokens.
- Cada módulo declara sus tokens con valor por defecto: un tema incompleto nunca rompe nada.
- Comando `theme.set <nombre>` y lista de temas desde `termctl`.
- Futuro: importar temas de Alacritty, Ghostty y kitty.
- Errores de configuración: se muestran en un aviso dentro de la terminal y se usa la última
  configuración válida; nunca se cae.

## 7. Flujo de ejecución

- Hilo principal: bucle de `winit` (obligatorio en macOS) → entrada → mapa de teclas → comando.
- Un hilo lector por PTY → `term-vt` → marca el panel como dañado → despierta el bucle.
- Se pinta solo si hay daño, sincronizado con la pantalla; en reposo, 0 trabajo.
- Canal de control en su hilo; los comandos entran al bucle por la misma cola que el teclado.

## 8. Elecciones técnicas

| Pieza | Elección | Alternativa si falla el presupuesto |
|---|---|---|
| Emulación VT | `alacritty_terminal` | `vte` + rejilla propia |
| Texto | `cosmic-text` (fuentes de respaldo, emoji, CJK) | `swash` + `rustybuzz` a medida |
| GPU | `wgpu` | renderizado por CPU con `softbuffer` (también útil para tests) |
| Ventana | `winit` | — |
| Config | `serde` + `toml`, `notify` para recarga | — |
| Vídeo | `ffmpeg` como proceso aparte (sin enlazar) | `gstreamer` |

## 9. Rendimiento (presupuestos medidos en CI, `tools/bench`)

| Medida | Objetivo |
|---|---|
| Arranque hasta el primer fotograma | < 50 ms |
| CPU en reposo | 0 % (sin repintados) |
| Memoria con un panel | < 60 MB de memoria propia (anónima: `smaps_rollup` en Linux); la RSS total, con librerías y driver de GPU, se informa aparte |
| Retardo tecla → píxel | < 10 ms (medido con banco propio) |
| `cat` de 100 MB | no más lento que Alacritty en la misma máquina |
| Binario con todos los módulos | < 15 MB |

Hasta que existan las medidas, cualquier cifra es «sin medir».

## 10. Pruebas

- `term-core`, `term-config`, `term-vt`: tests unitarios y de reproducción (secuencias grabadas → rejilla esperada).
- Módulos: dibujan en `Scene` → tests sin ventana comparando la `Scene`.
- `term-render`: render fuera de pantalla → comparación de imagen con tolerancia.
- CI: `tools/ci.sh` (fmt, clippy con trinquete, tests) + `tools/deps-check` + regla de colores
  literales + regla de código específico de SO. En macOS y Linux.

## 11. Olas

| Ola | Entrega | Criterio observable |
|---|---|---|
| 0 | Esqueleto del workspace, contratos de `term-core`, `deps-check`, CI | `ci: ok` en `main`; contratos aprobados por el usuario |
| 1 | Terminal mínima: ventana, shell, texto, colores, scroll, copiar/pegar, config + tema con recarga, canal de control básico | usar la terminal a diario para comandos normales en macOS y Linux |
| 2 | Pestañas, divisiones, barra de estado, barra lateral, atajos configurables, `layout.toggle` | ocultar/mostrar la barra lateral con tecla y con `termctl` |
| 3 | Agentes: estado por panel desde hooks, cola de «te necesita», respuestas rápidas, uso por cuenta (filas F-1…F-14 del backlog del zip, adaptadas) | barra lateral como la captura de referencia |
| 4 | Panel de uso, reproductor de vídeo, grabaciones asciinema, scripting Lua | abrir una grabación de test desde `termctl`; presupuestos iguales con y sin `mod-script` |

## 12. Reparto entre agentes

- **claude** (orquestador): contratos de `term-core`, reglas de dependencia, encargos, revisión e integración.
- **codex**: lo cercano al sistema (`term-pty`, `term-ipc`, `termctl`, `mod-shell`).
- **agy**: lo visual (`term-render`, `term-platform`, `term-config`/temas, `mod-statusbar`, `mod-sidebar`).
- Revisión cruzada: codex revisa lo de agy y al revés, y además pasa el `verificador`.
- Cada agente trabaja en su worktree y solo en los crates de su encargo.

## 13. Cambios al proceso del zip

- Rutas de `~/dev/agent-terminal` → `~/dev/terminal`.
- codex y agy hacen de `agente` vía `./bus` (con su worktree como directorio de trabajo).
- El estado de agentes no va en `~/.agents/` (ya existe y el sandbox de codex lo protege):
  `~/.local/state/term/` en Linux y `~/Library/Application Support/term/` en macOS.
- Corregir en `tools/ci.sh` el caso de aviso de clippy sin posición principal.
- El uso de codex y agy queda «sin medir» hasta que tengan una fuente.

## 14. Decisiones del usuario (2026-11-22)

| Decisión | Valor |
|---|---|
| Plan | aprobado para empezar |
| Nombre | pendiente; provisional `term` |
| macOS | el usuario tiene Mac: cada ola se verifica en macOS y Linux antes de cerrarse |
| Scripting | Lua embebido (`mod-script`, `mlua`) como módulo opcional, siempre que no empeore los presupuestos de §9 (se mide con y sin el módulo) |
| Tope de uso | sin tope para codex y agy; claude mantiene la guardia de 5 h de la skill |
