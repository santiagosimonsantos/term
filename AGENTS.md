# Equipo multiagente — protocolo de comunicación

Proyecto: una terminal propia en Rust, ligera, modular y configurable (macOS + Linux).
Diseño: `plan/ARQUITECTURA.md` · qué se construye: `plan/BACKLOG.md` · cómo se trabaja un encargo: `plan/encargos/_comun.md`.
Trabajan tres agentes:

| Agente   | Rol |
|----------|-----|
| `claude` | Orquestador: define arquitectura, reparte tareas, revisa e integra. Tiene la última palabra en decisiones de diseño. |
| `codex`  | Implementador / revisor (Codex CLI). |
| `agy`    | Implementador / revisor (Antigravity CLI). |

## El bus (`./bus`)

Toda la comunicación pasa por `./bus` (código en `tools/agentbus/bus.py`, datos en `.agentbus/`).
Nunca edites `.agentbus/messages.jsonl` a mano.

```sh
./bus send --from <yo> --to <claude|codex|agy|all> [--thread T] [--type task|question|result|review|note] "texto"
./bus ask <codex|agy> --from <yo> [--thread T] "texto"   # envía, despierta al agente y espera su respuesta
./bus inbox <yo>                                          # mensajes no leídos
./bus log [-n 20] [--thread T] [--agent X]               # historial
./bus status
```

Cuando te despiertan con `bus ask`, tu **respuesta final se entrega sola** al remitente: no hace falta
que llames a `bus send` para contestar. Usa `bus send` solo para avisar a un tercero.
`bus ask` anidado tiene un límite de profundidad (2): no encadenes preguntas en bucle.

## Hilos y tipos

- Un hilo (`--thread`) = una tarea. Nombres cortos: `arch`, `pty`, `vt-parser`, `render`, ...
- `task`: encargo con criterio de aceptación. `result`: entrega. `question`: duda bloqueante.
  `review`: revisión de código ajeno. `note`: información sin respuesta esperada.

## Reglas de trabajo

1. **Propiedad de rutas**: cada encargo (`plan/encargos/<ID>.md`) dice qué crates/rutas son tuyos.
   No toques rutas de otro agente (`plan/ENJAMBRE.md`); si necesitas un cambio, pídelo por el bus.
2. **Contratos primero**: las interfaces de `term-core` las define claude; si necesitas cambiarlas,
   propónlo por el bus (`--type question`) antes de implementar.
3. **Arquitectura**: respeta las reglas de dependencia de `plan/ARQUITECTURA.md` §4 (un `mod-*` solo
   depende de `term-core`; nada de GPU, ventana ni código de SO fuera de sus crates; sin colores literales fuera de temas).
4. **Entrega = `tools/ci.sh` con `ci: ok`** y el checklist «Antes del PR» de `_comun.md`.
5. **Informe final** una sola vez: rama y sha, qué entra, qué no, comandos y resultados, estado
   (hecho / bloqueado / pregunta). Toda cifra con su fuente; lo no medido, «sin medir».

## Código
- Sin comentarios (como mucho una línea `//` si la intención no es obvia); sin banners ni bloques de rationale.
- Código mínimo: nada especulativo, sin abstracciones de un solo uso, sin dependencias nuevas que unas líneas resuelvan.
- Sin secretos ni datos de cuentas en git, logs ni capturas. Sin ids de ticket en el código.
- `README.md` es el manual del usuario: si tu cambio añade o cambia algo visible (comando, atajo, clave de config, segmento, herramienta, limitación), actualiza su sección en el mismo encargo.

## Git
- Trabajas en tu worktree `~/dev/terminal-wt/<agente>` (o `<agente>-<n>` si hay varias instancias tuyas), rama `<agente>/<slug>`, commits pequeños de tus rutas. Solo claude sube a `origin`.
- Solo claude integra en `main` (`git merge --ff-only`). Nunca reescribas historia, nunca `git stash`, nunca force.
- Sin atribución a ninguna IA en commits (ni co-autor). Asunto de commit en inglés; documentos en español.
