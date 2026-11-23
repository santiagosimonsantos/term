#!/usr/bin/env python3
"""agentbus: bus de mensajes en ficheros para claude (orquestador), codex y agy.

Almacenamiento (en <raiz>/.agentbus/):
  messages.jsonl   log append-only de mensajes (uno JSON por línea)
  sessions.json    id de sesión persistente de cada agente CLI (codex/agy)
  cursors/<agent>  último id de mensaje leído por cada agente
  config.json      comandos/args de cada agente (editable)
  runs/            salida cruda de cada ejecución de agente (depuración)

Uso rápido:
  bus send --from claude --to codex "texto"      # deja un mensaje
  bus inbox codex                                # lee no leídos (avanza cursor)
  bus ask codex [--cwd WT] "texto"               # envía y despierta a codex (en su worktree); imprime su respuesta
  bus log [-n 20] [--thread T]                   # historial
  bus status | bus reset <agente>
"""
from __future__ import annotations

import argparse
import fcntl
import json
import os
import subprocess
import sys
import time
import uuid
from contextlib import contextmanager
from pathlib import Path

AGENTS = ("claude", "codex", "agy")
BROADCAST = "all"
MAX_DEPTH = int(os.environ.get("AGENTBUS_MAX_DEPTH", "2"))


def find_root() -> Path:
    env = os.environ.get("AGENTBUS_ROOT")
    if env:
        return Path(env).resolve()
    # raíz del repo donde vive este script (tools/agentbus/bus.py)
    return Path(__file__).resolve().parents[2]


ROOT = find_root()
BUS = ROOT / ".agentbus"
MSGS = BUS / "messages.jsonl"
SESS = BUS / "sessions.json"
CURS = BUS / "cursors"
RUNS = BUS / "runs"
CONF = BUS / "config.json"
LOCK = BUS / ".lock"

DEFAULT_CONFIG = {
    "codex": {
        "args": [
            "-c", "sandbox_mode=\"workspace-write\"",
            "--skip-git-repo-check",
        ],
        "timeout": 1800,
    },
    "agy": {
        "args": ["--sandbox"],
        "timeout": 1800,
    },
}


# ---------------------------------------------------------------- storage
def ensure() -> None:
    BUS.mkdir(exist_ok=True)
    CURS.mkdir(exist_ok=True)
    RUNS.mkdir(exist_ok=True)
    MSGS.touch(exist_ok=True)
    if not CONF.exists():
        CONF.write_text(json.dumps(DEFAULT_CONFIG, indent=2) + "\n")


@contextmanager
def locked():
    ensure()
    with open(LOCK, "w") as fh:
        fcntl.flock(fh, fcntl.LOCK_EX)
        try:
            yield
        finally:
            fcntl.flock(fh, fcntl.LOCK_UN)


def read_all() -> list[dict]:
    ensure()
    out = []
    with open(MSGS) as fh:
        for line in fh:
            line = line.strip()
            if line:
                try:
                    out.append(json.loads(line))
                except json.JSONDecodeError:
                    pass
    return out


def load_json(path: Path, default):
    try:
        return json.loads(path.read_text())
    except (FileNotFoundError, json.JSONDecodeError):
        return default


def save_json(path: Path, data) -> None:
    tmp = path.with_suffix(".tmp")
    tmp.write_text(json.dumps(data, indent=2, ensure_ascii=False) + "\n")
    tmp.replace(path)


def post(frm: str, to: str, body: str, thread: str | None = None,
         kind: str = "msg", reply_to: int | None = None, cwd: Path | None = None) -> dict:
    with locked():
        msgs = read_all()
        mid = (msgs[-1]["id"] + 1) if msgs else 1
        msg = {
            "id": mid,
            "ts": time.strftime("%Y-%m-%dT%H:%M:%S"),
            "from": frm,
            "to": to,
            "thread": thread or f"t{mid}",
            "type": kind,
            "reply_to": reply_to,
            "body": body.rstrip(),
        }
        if cwd and cwd != ROOT:
            msg["cwd"] = str(cwd)
        with open(MSGS, "a") as fh:
            fh.write(json.dumps(msg, ensure_ascii=False) + "\n")
    return msg


def instance() -> Path:
    return Path(os.environ.get("AGENTBUS_CWD", ROOT))


def cursor_file(agent: str, cwd: Path) -> Path:
    return CURS / session_key(agent, cwd).replace("/", "_")


def cursor(agent: str, cwd: Path = ROOT) -> int:
    for f in (cursor_file(agent, cwd), CURS / agent):
        try:
            return int(f.read_text().strip() or 0)
        except FileNotFoundError:
            pass
    return 0


def set_cursor(agent: str, mid: int, cwd: Path = ROOT) -> None:
    cursor_file(agent, cwd).write_text(str(mid))


def unread(agent: str, cwd: Path = ROOT) -> list[dict]:
    """Messages for one instance: those sent to its worktree plus those sent to no worktree."""
    c = cursor(agent, cwd)
    return [m for m in read_all()
            if m["id"] > c and m["from"] != agent and m["to"] in (agent, BROADCAST)
            and m.get("cwd") in (None, str(cwd))]


def fmt(m: dict) -> str:
    head = f"--- #{m['id']} [{m['ts']}] {m['from']} -> {m['to']} · hilo {m['thread']} · {m['type']}"
    if m.get("reply_to"):
        head += f" · responde a #{m['reply_to']}"
    return f"{head} ---\n{m['body']}\n"


# ---------------------------------------------------------------- wake agents
def build_prompt(agent: str, msgs: list[dict], reply_to: dict, cwd: Path) -> str:
    inbox = "\n".join(fmt(m) for m in msgs)
    where = "" if cwd == ROOT else f"\nTu directorio de trabajo es el worktree {cwd}: trabaja y commitea ahí, no en {ROOT}."
    return f"""[AGENTBUS] Eres el agente "{agent}" de un equipo multiagente que construye una terminal en Rust
en {ROOT}. Miembros: claude (orquestador), codex, agy. Lee AGENTS.md para el protocolo y las reglas del proyecto.{where}

Mensajes nuevos para ti:

{inbox}
Instrucciones:
- Atiende los mensajes. Tu RESPUESTA FINAL se entregará automáticamente a "{reply_to['from']}" en el hilo "{reply_to['thread']}",
  así que termina con un resumen claro: qué hiciste, ficheros tocados, estado (hecho / bloqueado / pregunta).
- Para hablar con otro agente durante tu turno: `./bus send --from {agent} --to <claude|codex|agy> --thread {reply_to['thread']} "texto"`
- Para preguntar a otro agente y esperar su respuesta: `./bus ask <agente> --from {agent} --thread {reply_to['thread']} "texto"`
- Respeta la propiedad de ficheros asignada por claude; no edites código de otro agente sin coordinarlo.
"""


def session_key(agent: str, cwd: Path) -> str:
    return agent if cwd == ROOT else f"{agent}@{cwd}"


def git_dirs(cwd: Path) -> list[str]:
    # codex protects .git even under writable_roots: open only what a worktree commit writes
    out = subprocess.run(["git", "-C", str(cwd), "rev-parse", "--absolute-git-dir", "--git-common-dir"],
                         capture_output=True, text=True)
    if out.returncode != 0:
        return []
    gd, common = out.stdout.split()
    common = (cwd / common).resolve()
    return [gd, *(str(common / d) for d in ("objects", "refs", "logs"))]


def with_model(agent: str, args: list[str], model: str | None) -> list[str]:
    if not model:
        return args
    if agent == "agy":
        out = [a for i, a in enumerate(args) if a != "--model" and (i == 0 or args[i - 1] != "--model")]
        return [*out, "--model", model]
    out = [a for i, a in enumerate(args) if not (a.startswith("model=") and i and args[i - 1] == "-c")]
    out = [a for i, a in enumerate(out) if not (a == "-c" and (i + 1 == len(out) or out[i + 1] == "-c" or out[i + 1].startswith("--")))]
    return [*out, "-c", f'model="{model}"']


def run_agent(agent: str, prompt: str, cwd: Path, model: str | None = None) -> tuple[str, str | None, Path]:
    conf = load_json(CONF, DEFAULT_CONFIG).get(agent, DEFAULT_CONFIG[agent])
    conf = {**conf, "args": with_model(agent, conf.get("args", []), model)}
    sessions = load_json(SESS, {})
    sid = sessions.get(session_key(agent, cwd))
    extra = [] if cwd == ROOT else [str(BUS), *git_dirs(cwd)]
    timeout = conf.get("timeout", 1800)
    stamp = time.strftime("%Y%m%d-%H%M%S")
    log = RUNS / f"{stamp}-{agent}-{uuid.uuid4().hex[:6]}.log"
    env = dict(os.environ, AGENTBUS_DEPTH=str(int(os.environ.get("AGENTBUS_DEPTH", "0")) + 1),
               AGENTBUS_ROOT=str(ROOT), AGENTBUS_SELF=agent, AGENTBUS_CWD=str(cwd))

    if agent == "codex":
        # solo flags válidos tanto para `exec` como para `exec resume` (-c, -m, --skip-git-repo-check...)
        roots = ["-c", f"sandbox_workspace_write.writable_roots={json.dumps(extra)}"] if extra else []
        cmd = ["codex", "exec", *(["resume", sid] if sid else []), "--json", *conf.get("args", []), *roots, "-"]
        p = subprocess.run(cmd, input=prompt, capture_output=True, text=True,
                           cwd=cwd, env=env, timeout=timeout)
        log.write_text(f"$ {' '.join(cmd)}\n\n{p.stdout}\n--- stderr ---\n{p.stderr}")
        text, new_sid = [], sid
        for line in p.stdout.splitlines():
            try:
                ev = json.loads(line)
            except json.JSONDecodeError:
                continue
            if ev.get("type") == "thread.started":
                new_sid = ev.get("thread_id", new_sid)
            item = ev.get("item") or {}
            if ev.get("type") == "item.completed" and item.get("type") == "agent_message":
                text.append(item.get("text", ""))
        reply = text[-1] if text else ""
        if p.returncode != 0 and not reply:
            raise RuntimeError(f"codex rc={p.returncode}: {p.stderr[-1500:]}")
        return reply, new_sid, log

    if agent == "agy":
        cmd = ["agy", "-p", prompt, "--output-format", "json", *conf.get("args", [])]
        for d in extra:
            cmd += ["--add-dir", d]
        if sid:
            cmd += ["--conversation", sid]
        p = subprocess.run(cmd, capture_output=True, text=True, cwd=cwd, env=env, timeout=timeout)
        log.write_text(f"$ agy -p <prompt> {' '.join(cmd[3:])}\n\n{p.stdout}\n--- stderr ---\n{p.stderr}")
        try:
            data = json.loads(p.stdout.strip().splitlines()[-1])
        except (json.JSONDecodeError, IndexError):
            raise RuntimeError(f"agy rc={p.returncode}: salida no JSON: {p.stdout[-800:]} {p.stderr[-800:]}")
        if data.get("status") not in (None, "SUCCESS") and not data.get("response"):
            raise RuntimeError(f"agy status={data.get('status')}: {p.stderr[-1500:]}")
        return data.get("response", ""), data.get("conversation_id", sid), log

    raise ValueError(f"no sé despertar a {agent}")


def wake(agent: str, reply_to: dict, cwd: Path = ROOT, model: str | None = None) -> dict:
    depth = int(os.environ.get("AGENTBUS_DEPTH", "0"))
    if depth >= MAX_DEPTH:
        raise RuntimeError(f"profundidad máxima de anidamiento ({MAX_DEPTH}) alcanzada; usa `bus send` en su lugar")
    msgs = unread(agent, cwd)
    if not msgs:
        msgs = [reply_to]
    reply, sid, log = run_agent(agent, build_prompt(agent, msgs, reply_to, cwd), cwd, model)
    with locked():
        sessions = load_json(SESS, {})
        if sid:
            sessions[session_key(agent, cwd)] = sid
            save_json(SESS, sessions)
        set_cursor(agent, max(m["id"] for m in msgs), cwd)
    return post(agent, reply_to["from"], reply or "(sin respuesta)", thread=reply_to["thread"],
                kind="reply", reply_to=reply_to["id"]) | {"log": str(log)}


# ---------------------------------------------------------------- CLI
def body_arg(parts: list[str]) -> str:
    if parts and parts != ["-"]:
        return " ".join(parts)
    if not sys.stdin.isatty():
        return sys.stdin.read()
    sys.exit("falta el texto del mensaje (argumento o stdin)")


def workdir(path: str | None) -> Path:
    if not path:
        return ROOT
    d = Path(path).expanduser().resolve()
    if not d.is_dir():
        sys.exit(f"bus: --cwd no existe: {d}")
    return d


def default_from() -> str:
    return os.environ.get("AGENTBUS_SELF", "claude")


def main() -> None:
    ap = argparse.ArgumentParser(prog="bus", description=__doc__,
                                 formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = ap.add_subparsers(dest="cmd", required=True)

    s = sub.add_parser("send", help="dejar un mensaje")
    s.add_argument("--from", dest="frm", default=None, choices=AGENTS)
    s.add_argument("--to", required=True, choices=(*AGENTS, BROADCAST))
    s.add_argument("--thread")
    s.add_argument("--type", default="msg", choices=("msg", "task", "question", "result", "review", "note"))
    s.add_argument("text", nargs="*")

    a = sub.add_parser("ask", help="enviar y despertar al agente (bloqueante); imprime su respuesta")
    a.add_argument("agent", choices=("codex", "agy"))
    a.add_argument("--from", dest="frm", default=None, choices=AGENTS)
    a.add_argument("--thread")
    a.add_argument("--type", default="task", choices=("msg", "task", "question", "review"))
    a.add_argument("--cwd", help="directorio de trabajo del agente (su worktree); por defecto la raíz")
    a.add_argument("--model", help="modelo solo para esta llamada (agy: `agy models`)")
    a.add_argument("text", nargs="*")

    w = sub.add_parser("wake", help="despertar a un agente con su bandeja pendiente, sin mensaje nuevo")
    w.add_argument("agent", choices=("codex", "agy"))
    w.add_argument("--cwd", help="directorio de trabajo del agente (su worktree); por defecto la raíz")

    i = sub.add_parser("inbox", help="mensajes no leídos")
    i.add_argument("agent", choices=AGENTS)
    i.add_argument("--peek", action="store_true", help="no avanzar el cursor")

    lg = sub.add_parser("log", help="historial")
    lg.add_argument("-n", type=int, default=20)
    lg.add_argument("--thread")
    lg.add_argument("--agent", help="solo mensajes de/para este agente")

    sub.add_parser("status", help="sesiones y pendientes")
    r = sub.add_parser("reset", help="olvidar la sesión de un agente (empezará conversación nueva)")
    r.add_argument("agent", choices=("codex", "agy"))

    args = ap.parse_args()
    ensure()

    if args.cmd == "send":
        m = post(args.frm or default_from(), args.to, body_arg(args.text), args.thread, args.type)
        print(f"enviado #{m['id']} ({m['from']} -> {m['to']}, hilo {m['thread']})")

    elif args.cmd == "ask":
        m = post(args.frm or default_from(), args.agent, body_arg(args.text), args.thread, args.type,
                 cwd=workdir(args.cwd))
        print(f"enviado #{m['id']} -> {args.agent}; esperando respuesta...", file=sys.stderr)
        r = wake(args.agent, m, workdir(args.cwd), args.model)
        print(fmt(r), end="")
        print(f"(log: {r['log']})", file=sys.stderr)

    elif args.cmd == "wake":
        pending = unread(args.agent, workdir(args.cwd))
        if not pending:
            sys.exit(f"{args.agent} no tiene mensajes pendientes")
        r = wake(args.agent, pending[-1], workdir(args.cwd))
        print(fmt(r), end="")

    elif args.cmd == "inbox":
        msgs = unread(args.agent, instance())
        for m in msgs:
            print(fmt(m))
        if not msgs:
            print("(sin mensajes nuevos)")
        elif not args.peek:
            with locked():
                set_cursor(args.agent, msgs[-1]["id"], instance())

    elif args.cmd == "log":
        msgs = read_all()
        if args.thread:
            msgs = [m for m in msgs if m["thread"] == args.thread]
        if args.agent:
            msgs = [m for m in msgs if args.agent in (m["from"], m["to"]) or m["to"] == BROADCAST]
        for m in msgs[-args.n:]:
            print(fmt(m))

    elif args.cmd == "status":
        sessions = load_json(SESS, {})
        print(f"raíz: {ROOT}")
        for ag in AGENTS:
            print(f"  {ag:7} sesión={sessions.get(ag, '-'):38} pendientes={len(unread(ag))}")
        for k, v in sessions.items():
            if "@" in k:
                print(f"  {k}: {v}")

    elif args.cmd == "reset":
        with locked():
            sessions = load_json(SESS, {})
            for k in [k for k in sessions if k == args.agent or k.startswith(args.agent + "@")]:
                sessions.pop(k)
            save_json(SESS, sessions)
        print(f"sesión de {args.agent} olvidada")


if __name__ == "__main__":
    try:
        main()
    except (RuntimeError, subprocess.TimeoutExpired) as e:
        sys.exit(f"bus: error: {e}")
