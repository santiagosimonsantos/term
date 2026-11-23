#!/usr/bin/env bash
set -euo pipefail

ROOT=$(cd "$(dirname "$0")/../.." && pwd)
cd "$ROOT"

if [[ ${1:-} == --help ]]; then
    printf 'Uso: tools/bench/run.sh [--dry-run]\n'
    exit 0
fi

if [[ ${1:-} == --dry-run ]]; then
    printf 'dry-run: compilar term y termctl con todos los features\n'
    printf 'dry-run: abrir term con tools/gui.sh y TERM_DEBUG=1\n'
    printf 'dry-run: medir primer frame, RSS, CPU idle y termctl→frame\n'
    printf 'dry-run: comparar cat de 100 MB con Alacritty si está instalado\n'
    printf 'dry-run: escribir evidence/codex/bench/<fecha>-<so>.md\n'
    exit 0
fi

if [[ $# -ne 0 ]]; then
    printf 'Uso: tools/bench/run.sh [--dry-run]\n' >&2
    exit 2
fi

for required in cargo python3 ps; do
    command -v "$required" >/dev/null || {
        printf 'Falta el comando requerido: %s\n' "$required" >&2
        exit 1
    }
done

if command -v timeout >/dev/null; then
    TIMEOUT=timeout
elif command -v gtimeout >/dev/null; then
    TIMEOUT=gtimeout
else
    printf 'Falta timeout (en macOS: brew install coreutils)\n' >&2
    exit 1
fi

case $(uname -s) in
    Linux) OS=linux ;;
    Darwin) OS=macos ;;
    *) printf 'SO no soportado: %s\n' "$(uname -s)" >&2; exit 1 ;;
esac

unset TERM_SOCKET
DATE=$(date +%F)
SHA=$(git rev-parse HEAD)
TERM_BIN=$ROOT/target/release/term
TERMCTL_BIN=$ROOT/target/release/termctl
IDLE_SECONDS=${IDLE_SECONDS:-10}
WARMUP_SECONDS=${WARMUP_SECONDS:-3}
FRAME_TIMEOUT=${FRAME_TIMEOUT:-45}
GUI_TIMEOUT=${GUI_TIMEOUT:-150}
printf 'Compilando release con todos los features…\n'
"$TIMEOUT" -k 5 240 cargo build -p term-app -p termctl --release --all-features
[[ -x $TERM_BIN && -x $TERMCTL_BIN ]] || {
    printf 'No se encontraron los binarios esperados en target/release\n' >&2
    exit 1
}

TMP=$(mktemp -d "${TMPDIR:-/tmp}/term-bench.XXXXXX")
HOME=$TMP/home
XDG_CONFIG_HOME=$TMP/config
XDG_STATE_HOME=$TMP/state
export HOME XDG_CONFIG_HOME XDG_STATE_HOME SHELL=/bin/sh
if [[ $OS == linux ]]; then
    SOCKET_DIR=$XDG_STATE_HOME/term
else
    SOCKET_DIR="$HOME/Library/Application Support/term"
fi
mkdir -p "$HOME" "$XDG_CONFIG_HOME" "$XDG_STATE_HOME"
chmod 700 "$HOME" "$XDG_CONFIG_HOME" "$XDG_STATE_HOME"

TERM_TIMEOUT_PID=
TERM_PID=
ALACRITTY_TIMEOUT_PID=

stop_term() {
    if [[ -n ${TERM_PID:-} ]] && kill -0 "$TERM_PID" 2>/dev/null; then
        kill -TERM "$TERM_PID" 2>/dev/null || true
        for _ in {1..50}; do
            kill -0 "$TERM_PID" 2>/dev/null || break
            sleep 0.1
        done
        kill -KILL "$TERM_PID" 2>/dev/null || true
    elif [[ -n ${TERM_TIMEOUT_PID:-} ]]; then
        kill -TERM "$TERM_TIMEOUT_PID" 2>/dev/null || true
    fi
    if [[ -n ${TERM_TIMEOUT_PID:-} ]]; then
        wait "$TERM_TIMEOUT_PID" 2>/dev/null || true
    fi
    TERM_PID=
    TERM_TIMEOUT_PID=
}

cleanup() {
    stop_term
    if [[ -n ${ALACRITTY_TIMEOUT_PID:-} ]]; then
        kill -TERM "$ALACRITTY_TIMEOUT_PID" 2>/dev/null || true
        wait "$ALACRITTY_TIMEOUT_PID" 2>/dev/null || true
    fi
    rm -rf "$TMP"
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

write_shell_config() {
    mkdir -p "$XDG_CONFIG_HOME/term"
    cat > "$XDG_CONFIG_HOME/term/config.toml" <<'TOML'
[layout]
center = "tabs(shell)"
TOML
}

write_cat_config() {
    mkdir -p "$XDG_CONFIG_HOME/term"
    python3 - "$XDG_CONFIG_HOME/term/config.toml" <<'PY'
import json
import sys

path = sys.argv[1]
with open(path, "w", encoding="utf-8") as output:
    output.write('[layout]\ncenter = "tabs(shell)"\n\n[modules.shell]\n')
    output.write('program = "/bin/sh"\n')
    output.write('args = ' + json.dumps(["-c", 'exec /bin/sh "$BENCH_SCRIPT"']) + '\n')
PY
}

wait_socket() {
    local owner=$1 deadline=$((SECONDS + 10))
    while ((SECONDS < deadline)); do
        TERM_SOCKET_PATH=$(find "$SOCKET_DIR" -type s -print -quit 2>/dev/null || true)
        [[ -n $TERM_SOCKET_PATH ]] && return 0
        kill -0 "$owner" 2>/dev/null || return 1
        sleep 0.1
    done
    return 1
}

wait_file() {
    local path=$1 seconds=$2 owner=${3:-}
    local deadline=$((SECONDS + seconds))
    while ((SECONDS < deadline)); do
        [[ -s $path ]] && return 0
        if [[ -n $owner ]] && ! kill -0 "$owner" 2>/dev/null; then
            return 1
        fi
        sleep 0.1
    done
    return 1
}

frame_count() {
    awk '/frame [0-9]+ at / { n++ } END { print n+0 }' "$1"
}

wait_first_frame() {
    local log=$1 owner=$2 deadline=$((SECONDS + FRAME_TIMEOUT))
    while ((SECONDS < deadline)); do
        grep -q 'frame 1 at ' "$log" && return 0
        kill -0 "$owner" 2>/dev/null || return 1
        sleep 0.1
    done
    return 1
}

launch_term() {
    local log=$1 pidfile=$2
    : > "$log"
    rm -f "$pidfile"
    BENCH_BIN=$TERM_BIN BENCH_PIDFILE=$pidfile TERM_DEBUG=1 \
        "$TIMEOUT" -k 5 "$GUI_TIMEOUT" "$ROOT/tools/gui.sh" \
        /bin/sh -c 'echo "$$" > "$BENCH_PIDFILE"; exec "$BENCH_BIN"' \
        > "$log" 2>&1 &
    TERM_TIMEOUT_PID=$!
    if ! wait_file "$pidfile" 20 "$TERM_TIMEOUT_PID"; then
        printf 'term no arrancó; log: %s\n' "$log" >&2
        return 1
    fi
    TERM_PID=$(cat "$pidfile")
    if ! wait_first_frame "$log" "$TERM_PID"; then
        printf 'term no dibujó el primer frame; log: %s\n' "$log" >&2
        return 1
    fi
    if ! wait_socket "$TERM_PID"; then
        printf 'term no creó el socket IPC; log: %s\n' "$log" >&2
        return 1
    fi
}

monotonic_ns() {
    python3 -c 'import time; print(time.monotonic_ns())'
}

cpu_seconds() {
    python3 - "$1" <<'PY'
import os
import subprocess
import sys

pid = sys.argv[1]
if sys.platform.startswith("linux"):
    raw = open(f"/proc/{pid}/stat", encoding="ascii").read()
    fields = raw[raw.rfind(")") + 1:].split()
    ticks = int(fields[11]) + int(fields[12])
    seconds = ticks / os.sysconf("SC_CLK_TCK")
else:
    raw = subprocess.check_output(["ps", "-o", "time=", "-p", pid], text=True).strip()
    days = 0
    if "-" in raw:
        day, raw = raw.split("-", 1)
        days = int(day)
    parts = raw.split(":")
    if len(parts) == 3:
        hours, minutes, secs = parts
    else:
        hours, minutes, secs = "0", parts[0], parts[1]
    seconds = days * 86400 + int(hours) * 3600 + int(minutes) * 60 + float(secs)
print(f"{seconds:.9f}")
PY
}

stat_bytes() {
    if [[ $OS == macos ]]; then
        stat -f%z "$1"
    else
        stat -c%s "$1"
    fi
}

write_shell_config
START_LOG=$TMP/start.log
PID_FILE=$TMP/term.pid
launch_term "$START_LOG" "$PID_FILE"
FIRST_FRAME_S=$(sed -n 's/.*frame 1 at \([0-9.][0-9.]*\)s.*/\1/p' "$START_LOG" | head -n 1)
FIRST_FRAME_MS=$(python3 -c 'import sys; print(f"{round(float(sys.argv[1])*100)*10:.0f}")' "$FIRST_FRAME_S")
sleep "$WARMUP_SECONDS"
RSS_KB=$(ps -o rss= -p "$TERM_PID" | tr -d ' ')
RSS_MIB=$(python3 -c 'import sys; print(f"{int(sys.argv[1])/1024:.2f}")' "$RSS_KB")
if [[ $OS == linux && -r /proc/$TERM_PID/smaps_rollup ]]; then
    ANON_KB=$(awk '$1 == "RssAnon:" || $1 == "Anonymous:" { value=$2 } END { if (value == "") exit 1; print value }' "/proc/$TERM_PID/smaps_rollup" || true)
    if [[ -n $ANON_KB ]]; then
        ANON_MIB=$(python3 -c 'import sys; print(f"{int(sys.argv[1])/1024:.2f}")' "$ANON_KB")
        ANON_FIELD=$(awk '$1 == "RssAnon:" || $1 == "Anonymous:" { print $1; exit }' "/proc/$TERM_PID/smaps_rollup")
        ANON_RESULT="${ANON_MIB} MiB (${ANON_FIELD} ${ANON_KB} kB; smaps_rollup)"
    else
        ANON_RESULT='sin medir (campo anónimo no disponible)'
    fi
else
    ANON_RESULT='sin medir (solo Linux)'
fi
FRAMES_BEFORE=$(frame_count "$START_LOG")
CPU_BEFORE=$(cpu_seconds "$TERM_PID")
CPU_START_NS=$(monotonic_ns)
sleep "$IDLE_SECONDS"
CPU_END_NS=$(monotonic_ns)
CPU_AFTER=$(cpu_seconds "$TERM_PID")
FRAMES_AFTER=$(frame_count "$START_LOG")
CPU_IDLE=$(python3 -c 'import sys; d=float(sys.argv[1])-float(sys.argv[2]); t=(int(sys.argv[3])-int(sys.argv[4]))/1e9; print(f"{100*d/t:.3f}")' "$CPU_AFTER" "$CPU_BEFORE" "$CPU_END_NS" "$CPU_START_NS")

MEASUREMENTS=$(python3 - "$TERMCTL_BIN" "$TERM_SOCKET_PATH" "$START_LOG" <<'PY'
import re
import statistics
import subprocess
import sys
import time

termctl, socket_path, log_path = sys.argv[1:]
baseline = []
latency = []
note = ""
frame = re.compile(rb"frame [0-9]+ at ")

with open(log_path, "rb") as log:
    for _ in range(5):
        began = time.perf_counter_ns()
        result = subprocess.run(
            [termctl, "--socket", socket_path, "list"],
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
        )
        if result.returncode:
            note = "termctl list falló al medir la base"
            break
        baseline.append(time.perf_counter_ns() - began)

    if not note:
        for opacity in ("0.91", "0.92", "0.93", "0.94", "0.95"):
            log.seek(0, 2)
            offset = log.tell()
            began = time.perf_counter_ns()
            result = subprocess.run(
                [termctl, "--socket", socket_path, "run", "window.opacity", opacity],
                stdout=subprocess.DEVNULL,
                stderr=subprocess.DEVNULL,
            )
            if result.returncode:
                note = "termctl no pudo conectar con la instancia"
                break
            deadline = time.perf_counter() + 5
            found = False
            while time.perf_counter() < deadline:
                log.seek(offset)
                lines = log.read()
                if any(frame.search(line) for line in lines.splitlines()):
                    found = True
                    break
                time.sleep(0.001)
            if not found:
                note = "no apareció un frame después del comando"
                break
            latency.append(time.perf_counter_ns() - began)

median_ms = lambda samples: f"{statistics.median(samples) / 1e6:.3f}" if samples else ""
base_ms = median_ms(baseline)
latency_ms = median_ms(latency)
adjusted_ms = f"{max(0.0, float(latency_ms) - float(base_ms)):.3f}" if base_ms and latency_ms else ""
print("|".join((base_ms, latency_ms, adjusted_ms, note)))
PY
)
IFS='|' read -r BASELINE_MS LATENCY_MS ADJUSTED_MS LATENCY_NOTE <<< "$MEASUREMENTS"
if [[ -n $LATENCY_MS ]]; then
    if [[ -n $BASELINE_MS ]]; then
        LATENCY_RESULT="cota superior del proxy: termctl→frame ${LATENCY_MS} ms; base termctl list ${BASELINE_MS} ms; diferencia ${ADJUSTED_MS} ms (medianas)"
    else
        LATENCY_RESULT="sin base; termctl→frame ${LATENCY_MS} ms"
    fi
    [[ -z $LATENCY_NOTE ]] || LATENCY_RESULT+="; ${LATENCY_NOTE}"
else
    LATENCY_RESULT="sin medir; ${LATENCY_NOTE:-sin muestras}"
fi
stop_term

CAT_BYTES=100000000
CAT_FILE=$TMP/cat-100mb.txt
python3 - "$CAT_FILE" <<'PY'
import sys

block = b"x" * 1_000_000
with open(sys.argv[1], "wb") as output:
    for _ in range(100):
        output.write(block)
PY
CAT_SCRIPT=$TMP/cat-bench.sh
cat > "$CAT_SCRIPT" <<'SH'
#!/bin/sh
python3 -c 'import time; print(time.monotonic_ns())' > "$BENCH_START"
cat "$BENCH_DATA"
python3 -c 'import time; print(time.monotonic_ns())' > "$BENCH_END"
printf '\n__TERM_BENCH_DONE__\n'
SH
chmod 700 "$CAT_SCRIPT"
export BENCH_DATA=$CAT_FILE BENCH_SCRIPT=$CAT_SCRIPT
BENCH_START=$TMP/term-cat.start BENCH_END=$TMP/term-cat.end
export BENCH_START BENCH_END
write_cat_config
CAT_TERM_MS=sin\ medir
if launch_term "$TMP/term-cat.log" "$TMP/term-cat.pid" \
    && wait_file "$BENCH_END" 120 "$TERM_TIMEOUT_PID"; then
    CAT_TERM_MS=$(python3 -c 'import sys; print(f"{(int(open(sys.argv[2]).read())-int(open(sys.argv[1]).read()))/1e6:.3f}")' "$BENCH_START" "$BENCH_END")
else
    CAT_TERM_MS='sin medir (term no terminó cat)'
fi
stop_term

ALACRITTY_MS='sin medir (Alacritty no instalado)'
if command -v alacritty >/dev/null; then
    BENCH_START=$TMP/alacritty-cat.start BENCH_END=$TMP/alacritty-cat.end
    export BENCH_START BENCH_END
    ALACRITTY_LOG=$TMP/alacritty-cat.log
    : > "$ALACRITTY_LOG"
    "$TIMEOUT" -k 5 120 "$ROOT/tools/gui.sh" alacritty -e /bin/sh "$CAT_SCRIPT" \
        > "$ALACRITTY_LOG" 2>&1 &
    ALACRITTY_TIMEOUT_PID=$!
    if wait_file "$BENCH_END" 110 "$ALACRITTY_TIMEOUT_PID"; then
        ALACRITTY_MS=$(python3 -c 'import sys; print(f"{(int(open(sys.argv[2]).read())-int(open(sys.argv[1]).read()))/1e6:.3f}")' "$BENCH_START" "$BENCH_END")
        wait "$ALACRITTY_TIMEOUT_PID" 2>/dev/null || true
        ALACRITTY_TIMEOUT_PID=
    else
        ALACRITTY_MS='sin medir (Alacritty no terminó cat)'
        kill -TERM "$ALACRITTY_TIMEOUT_PID" 2>/dev/null || true
        wait "$ALACRITTY_TIMEOUT_PID" 2>/dev/null || true
        ALACRITTY_TIMEOUT_PID=
    fi
fi

if [[ $CAT_TERM_MS != sin\ medir* && $ALACRITTY_MS != sin\ medir* ]]; then
    CAT_RESULT="term ${CAT_TERM_MS} ms; Alacritty ${ALACRITTY_MS} ms"
else
    CAT_RESULT="term ${CAT_TERM_MS} ms; Alacritty ${ALACRITTY_MS}"
fi
BIN_BYTES=$(stat_bytes "$TERM_BIN")
BIN_MIB=$(python3 -c 'import sys; print(f"{int(sys.argv[1])/1048576:.2f}")' "$BIN_BYTES")

MACHINE=$(uname -srm)
if [[ $OS == linux ]] && [[ -r /proc/cpuinfo ]]; then
    CPU_MODEL=$(awk -F: '/model name/ {gsub(/^ +/, "", $2); print $2; exit}' /proc/cpuinfo)
elif [[ $OS == macos ]]; then
    CPU_MODEL=$(sysctl -n machdep.cpu.brand_string 2>/dev/null || uname -m)
else
    CPU_MODEL=$(uname -m)
fi
MACHINE="$MACHINE; $CPU_MODEL"
REPORT_DIR=$ROOT/evidence/codex/bench
REPORT=$REPORT_DIR/$DATE-$OS.md
mkdir -p "$REPORT_DIR"
cat > "$REPORT" <<EOF
# Bench de T-9 — $DATE ($OS)

SHA medido: $SHA  
Máquina: $MACHINE  
Comando de ejecución: tools/bench/run.sh  
Configuración y estado: directorios temporales XDG; panel central shell. Ventanas abiertas únicamente con tools/gui.sh.

| Medida | Objetivo | Resultado | Comando / método | SHA | Máquina |
|---|---:|---|---|---|---|
| Arranque hasta primer fotograma | < 50 ms | ${FIRST_FRAME_MS} ms (resolución 10 ms) | Desde Instant::now() al inicio de main hasta el log posterior a render_frame | $SHA | $MACHINE |
| CPU en reposo | 0 % | ${CPU_IDLE} %; frames ${FRAMES_BEFORE}→${FRAMES_AFTER} durante ${IDLE_SECONDS} s | CPU del proceso durante intervalo tras ${WARMUP_SECONDS} s de calentamiento; ps /proc | $SHA | $MACHINE |
| Memoria con un panel | < 60 MB | ${RSS_MIB} MiB RSS; ${ANON_RESULT} | ps -o rss tras primer frame y calentamiento; smaps_rollup en Linux | $SHA | $MACHINE |
| Retardo tecla→píxel | < 10 ms | ${LATENCY_RESULT} | termctl list para base; termctl run window.opacity hasta siguiente frame. Cota superior de un proxy IPC→render: incluye arranque de termctl y sondeo de frames cada 1 ms, que añade ≤1 ms; no es tecla física | $SHA | $MACHINE |
| cat de 100 MB | no más lento que Alacritty | ${CAT_RESULT} | cat de ${CAT_BYTES} bytes ASCII por PTY; tiempo de escritura/completado medido con CLOCK_MONOTONIC dentro del hijo | $SHA | $MACHINE |
| Binario con todos los módulos | < 15 MB | ${BIN_MIB} MiB (${BIN_BYTES} bytes) | cargo build -p term-app -p termctl --release --all-features; stat target/release/term; compilado sin strip | $SHA | $MACHINE |

La fila de latencia no mide una tecla física: no hay API de inyección de teclado en termctl y el banco no envía pulsaciones a ventanas. El proxy IPC→frame incluye el despacho del comando y el render del fotograma. En macOS, repetir el mismo comando; se guarda como DATE-macos.md.

## Pasos macOS

Instalar timeout con brew install coreutils y ejecutar tools/bench/run.sh desde la raíz del repositorio.
EOF

printf 'Informe: %s\n' "${REPORT#$ROOT/}"
