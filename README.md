# term

Terminal propia en Rust para macOS y Linux, modular y configurable, pensada para trabajar con muchos agentes de IA a la vez (Claude Code, codex, agy).

Estado: Linux probado; macOS sin probar. Diseño en `plan/ARQUITECTURA.md`, progreso en `plan/BACKLOG.md`.

## Compilar e instalar

Requisitos: Rust estable (`cargo`), una GPU con Vulkan (Linux) o Metal (macOS). Opcionales: `jq` (hooks de agentes), `notify-send` (notificaciones en Linux), `ffmpeg`/`ffprobe` (`video.open`).

```sh
cargo build --release -p term-app -p termctl
install -m 755 target/release/term target/release/termctl ~/.local/bin/
```

- `term`: la terminal. `termctl`: la maneja desde fuera (otra terminal, scripts, agentes).
- Cada módulo es una feature de cargo y todos van por defecto (`mod-shell`, `tabs`, `sidebar`, `statusbar`, `agents`, `usage`, `inbox`, `video`, `script`). Sin alguno: `cargo build --release -p term-app --no-default-features --features mod-shell,tabs`.
- Entrada en el lanzador de apps (Linux): `~/.local/share/applications/term.desktop` con `Exec=$HOME/.local/bin/term`.
- Comprobar el código: `tools/ci.sh` (formato, clippy, tests y guardas de arquitectura).

## Configuración

`~/.config/term/config.toml` (Linux) o `~/Library/Application Support/term/config.toml` (macOS). Guardar el fichero aplica los cambios sin reiniciar; un error se avisa y se sigue con la última configuración válida.

```toml
theme = "nocturno"                       # nocturno, papel o uno tuyo en themes/
font = { family = "JetBrains Mono", size = 13.5, line_height = 1.15 }
window = { padding = 8, opacity = 0.97, blur = true }
cursor = { style = "block", blink = false }            # block, beam o underline

[layout]
center = "tabs(shell)"                                    # pestañas de shells
left   = { component = "sidebar", visible = true }        # barra lateral
bottom = { component = "statusbar", visible = true }      # barra de estado

[keys]
"ctrl+shift+n" = "tab.new"                                # añade o cambia atajos

[modules.shell]
program = "/bin/zsh"                                      # por defecto, $SHELL
paste_to_file = 4096                                      # pegados más grandes van a un fichero privado

[modules.statusbar]
left  = ["title"]
right = ["usage", "inbox", "tabs", "clock"]

[modules.usage]
accounts = { main = "~/.claude" }                         # nombre = CLAUDE_CONFIG_DIR
warn = 80                                                 # % para color de aviso
over = 95                                                 # % para color de tope y notificación

[modules.agents]
accounts = { main = "~/.claude" }                         # cuentas para agents.launch / agents.resume

[modules.inbox]
bus = "~/dev/terminal/.agentbus"                          # bus de agentes a vigilar
orq = "<ruta del buzón de tools/orq-msg.sh>"              # opcional

[modules.video]
enabled = false                                           # true activa cast.open y video.open
```

Temas: `themes/*.toml` con tokens semánticos (`terminal.*`, `ui.*`, `agents.state.*`…); un tema puede heredar de otro con `extends = "base"`.

### Scripting en Lua (`init.lua`)

Si existe `~/.config/term/init.lua` (o `~/Library/Application Support/term/init.lua` en macOS), el módulo `script` (Lua 5.4) lo carga al arrancar y al recargar la configuración (también al guardar `.lua`). Sin `init.lua` no hace nada en reposo.

```lua
term.command("saludo", "muestra un aviso", function(args)
  term.notify("Hola", args[1] or "")
  term.run("layout.toggle sidebar")
end)
term.on("pane.opened", function(p) term.notify("Panel", p.title or "") end)
term.key("ctrl+shift+h", "lua.saludo mundo")
```

- API: `term.command(nombre, ayuda, fn(args))` registra `lua.<nombre>`; `term.on(evento, fn(carga))` recibe la carga JSON como tabla Lua; `term.run("cmd args")` ejecuta un comando; `term.key(acorde, "cmd")` añade un atajo (`[keys]` en `config.toml` siempre gana); `term.notify(título, cuerpo)` lanza una notificación.
- Cada llamada a Lua corre en su propio hilo con un límite de 50 ms y 256 MiB de memoria (que `pcall`/`xpcall`/`coroutine.resume` no pueden tragar); el error se registra y notifica una vez sin tumbar la terminal.

## Atajos por defecto

| Acción | Linux | macOS |
|---|---|---|
| Pestaña nueva | `ctrl+shift+t` | `cmd+t` |
| Cerrar panel | `ctrl+shift+w` | `cmd+w` |
| Pestaña siguiente / anterior | `ctrl+tab` / `ctrl+shift+tab` | `cmd+shift+]` / `cmd+shift+[` |
| Dividir a la derecha / abajo | `ctrl+shift+d` / `ctrl+shift+e` | `cmd+d` / `cmd+shift+d` |
| Mover el foco | `ctrl+alt+flechas` | `cmd+alt+flechas` |
| Mostrar u ocultar la barra lateral | `ctrl+shift+b` | `cmd+b` |
| Letra más grande / más pequeña / la de la config | `ctrl+=` / `ctrl+-` / `ctrl+0` | `cmd+=` / `cmd+-` / `cmd+0` |

Ratón: clic en pestañas (× cierra, + abre), en paneles de la barra lateral (enfoca), rueda para desplazar, selección para copiar.

## La barra de estado

Segmentos que se eligen y ordenan en `[modules.statusbar] left` / `right`:

| Segmento | Qué muestra |
|---|---|
| `title` | Título del panel con foco (el que pone el programa por OSC, o el de la pestaña). |
| `usage` | Uso de cada cuenta de Claude en 5 h y 7 d (`main 34 % · 7d 61 %`), en verde, ámbar desde `warn` y rojo desde `over`; al cruzar `over`, notificación. «sin datos» = falta `usage-last.json` (ver abajo). |
| `inbox` | Mensajes sin leer del bus de agentes por destinatario (`✉ claude 3 · codex 1`); oculto si no hay ninguno. |
| `tabs` | Pestaña activa / total (`2/5`). |
| `clock` | Hora (`HH:MM`); solo repinta al cambiar el minuto. |

### Uso por cuenta: `usage-last.json`

Claude Code no deja el uso en ningún fichero; lo recibe su `statusLine`. `tools/statusline-usage.sh` guarda ese dato en `$CLAUDE_CONFIG_DIR/usage-last.json` y, si ya tenías un `statusLine`, lo sigue ejecutando (ponlo en `STATUSLINE_NEXT`). En el `settings.json` de cada cuenta:

```json
{ "statusLine": { "type": "command", "command": "/ruta/a/terminal/tools/statusline-usage.sh" } }
```

`tools/uso.sh [config_dir…]` imprime lo mismo en la terminal, más las bolsas de agy si `tools/agy-statusline.sh` está puesto como `statusLine` de agy.

## La barra lateral y los agentes

La barra lateral lista pestañas y paneles. Si un agente corre en un panel, muestra su estado (`working`, `waiting`, `error`, `done`), cuenta, modelo, % de contexto y rama; los que esperan van arriba, en orden de llegada.

Para que esto funcione, cada agente tiene que avisar a la terminal con `tools/hooks/term-hook.sh`, que escribe el estado del panel en `~/.local/state/term/panes/<panel>.json`. Cómo engancharlo en Claude Code, codex y agy: `tools/hooks/README.md`. La terminal exporta a cada shell `TERM_PANE` (su panel) y `TERM_SOCKET` (su canal de control).

Además:
- **Te necesita**: `agents.next-waiting` salta al primer agente que espera; `agents.reply <panel|all> <texto>` le responde (pega y pulsa Intro).
- **Lanzar un agente**: `agents.launch <cuenta> <repo> <rama>` crea (o reutiliza) el worktree `<repo>-wt/<rama>` y abre Claude Code en él con esa cuenta. `agents.resume <cuenta> [<repo>]` abre `claude --resume` en esa cuenta.
- **Colisiones**: si dos paneles del mismo repositorio modifican el mismo fichero, notificación y aviso en el estado.
- **CI por panel**: `tools/ci.sh` deja `target/ci/result.json`; cada panel sabe si el CI de su rama está en verde, en rojo o desfasado.
- **Pegados grandes**: se guardan en un fichero privado y se pega su ruta.

## termctl

```sh
termctl list                                   # comandos disponibles
termctl run tab.new                            # cualquier comando
termctl run tab.new shell '{"cwd": "/tmp", "env": {"X": "1"}, "title": "prueba"}'
termctl run pane.split right
termctl run theme.set papel
termctl run window.opacity 0.85
termctl run layout.toggle sidebar
termctl run app.notify "título" "texto"
```

Con varias terminales abiertas, `--socket <ruta>` o `TERM_SOCKET` eligen cuál (dentro de un panel ya está puesto).

| Comandos | |
|---|---|
| Pestañas | `tab.new [componente] [json]`, `tab.close`, `tab.next`, `tab.prev`, `tab.select <n>`, `tab.move <left\|right>` |
| Paneles | `pane.split <right\|down>`, `pane.close`, `pane.focus <next\|prev\|left\|right\|up\|down\|<panel>>` |
| Ventana y tema | `layout.toggle <zona>`, `layout.overlay <componente>`, `theme.set <nombre>`, `window.opacity <0..1>`, `font.size <n\|+n\|-n\|reset>` (6–72, no se guarda en la config), `app.notify <título> [texto]` |
| Shell | `shell.new`, `shell.copy`, `shell.paste`, `shell.scroll <n\|top\|bottom>`, `shell.send [--submit] <panel> <texto>` |
| Agentes | `agents.next-waiting`, `agents.reply <panel\|all> <texto>`, `agents.launch <cuenta> <repo> <rama>`, `agents.resume <cuenta> [<repo>]` |
| Uso | `usage.open` (abre `usage-panel` como overlay; también con `tab.new usage-panel`; lee las cuentas de `[modules.usage]`, `~/.codex` y `~/.gemini/antigravity-cli` solo al abrirse y guarda caché en `<estado>/usage-index.json`; `1`–`4` o `←`/`→` cambian el periodo, clic en agente filtra, `esc` cierra) |
| Grabaciones y vídeo | `cast.open <fichero>` y `video.open [--overlay] <fichero>` (requieren `[modules.video] enabled = true`; `space` pausa/sigue, `←`/`→` ±5 s, `+`/`-` velocidad 0,25×–4×; en vídeo también `.`/`,` fotograma adelante en pausa / atrás, sin audio, requiere `ffmpeg`) |
| Lua | `lua.<nombre> [args...]` (comandos definidos con `term.command` en `init.lua`) |

## Herramientas del repo

| Herramienta | Para qué |
|---|---|
| `tools/ci.sh` | CI local; `ci: ok` es la condición para integrar. |
| `tools/bench/run.sh` | Mide arranque, CPU en reposo, memoria, retardo, `cat` de 100 MB frente a Alacritty y tamaño del binario. Informe en `evidence/codex/bench/`. |
| `tools/enjambre.sh [--md]` | Qué agente trabaja en qué rama y worktree, desde los paneles vivos. |
| `tools/worktrees.sh [--prune]` | Estado de los worktrees; `--prune` borra los mezclados, limpios y sin agente, solo si respondes `si`. |
| `tools/uso.sh` | Uso de cada cuenta de Claude y de agy. |
| `tools/hooks/` | Hook de estado para Claude Code, codex y agy. |
| `./bus` | Bus de mensajes entre agentes (ver `AGENTS.md`). |

## Limitaciones conocidas

- Arranque ≈ 250 ms (objetivo 50 ms); `cat` de 100 MB ≈ 5 % más lento que Alacritty (`plan/BACKLOG.md`, P-1 y P-4).
- Cambiar `[layout]` en caliente pierde las pestañas creadas después (N-2).
- Vídeo (`video.open`): cada fotograma ocupa una textura nueva en la GPU y se guardan hasta 120; en un panel grande puede usar cientos de MB de memoria de vídeo (V-1).
- macOS: sin probar; la notificación se muestra pero el clic no vuelve a la terminal.
