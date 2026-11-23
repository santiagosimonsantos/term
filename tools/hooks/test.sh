#!/bin/sh
set -eu

root=$(CDPATH= cd "$(dirname "$0")/../.." && pwd)
tmp=$(mktemp -d "${TMPDIR:-/tmp}/term-hook.XXXXXX")
trap 'rm -rf "$tmp"' EXIT HUP INT TERM
script=$root/tools/hooks/term-hook.sh
state=$tmp/state
account=$tmp/claude-account
mkdir -p "$account"
printf '%s\n' '{"hooks":{}}' > "$account/settings.json"

TERM_HOOK_STATE_DIR=$state TERM_PANE= "$script" <<'JSON'
{"hook_event_name":"SessionStart"}
JSON
[ ! -e "$state/panes" ]

CLAUDE_CONFIG_DIR=$account TERM_HOOK_STATE_DIR=$state TERM_PANE=41 "$script" <<'JSON'
{"hook_event_name":"UserPromptSubmit","cwd":"/tmp/project","model":"claude-sonnet","effort":"high","context_window":{"used_percentage":31.5}}
JSON
python3 - "$state/panes/41.json" <<'PY'
import json, sys
with open(sys.argv[1], encoding="utf-8") as f:
    data = json.load(f)
assert data["pane"] == 41
assert data["agent"] == "claude"
assert data["account"] == "claude-account"
assert data["model"] == "claude-sonnet"
assert data["effort"] == "high"
assert data["context_pct"] == 31.5
assert data["state"] == "working"
assert data["cwd"] == "/tmp/project"
assert isinstance(data["branch"], str)
assert isinstance(data["since"], int)
PY

CLAUDE_CONFIG_DIR=$account TERM_HOOK_STATE_DIR=$state TERM_PANE=41 "$script" <<'JSON'
{"hook_event_name":"Notification","notification_type":"permission_prompt"}
JSON
python3 - "$state/panes/41.json" <<'PY'
import json, sys
with open(sys.argv[1], encoding="utf-8") as f:
    assert json.load(f)["state"] == "waiting"
PY

TERM_HOOK_STATE_DIR=$state TERM_PANE=41 "$script" <<'JSON'
{"hook_event_name":"PostToolUseFailure"}
JSON
python3 - "$state/panes/41.json" <<'PY'
import json, sys
with open(sys.argv[1], encoding="utf-8") as f:
    assert json.load(f)["state"] == "error"
PY

TERM_HOOK_STATE_DIR=$state TERM_HOOK_AGENT=codex TERM_PANE=42 "$script" '{"type":"agent-turn-complete","model":"gpt-test"}'
python3 - "$state/panes/42.json" <<'PY'
import json, sys
with open(sys.argv[1], encoding="utf-8") as f:
    data = json.load(f)
assert data["agent"] == "codex"
assert data["state"] == "done"
assert data["model"] == "gpt-test"
assert "account" not in data
PY

before=$(cksum "$state/panes/42.json")
TERM_HOOK_STATE_DIR=$state TERM_HOOK_AGENT=codex TERM_PANE=42 "$script" 2> "$tmp/malformed.stderr" <<'JSON'
{broken
JSON
[ "$before" = "$(cksum "$state/panes/42.json")" ]

TERM_HOOK_STATE_DIR=$state TERM_HOOK_AGENT=codex TERM_PANE=42 "$script" <<'JSON'
{"type":"unrecognized-event"}
JSON
[ "$before" = "$(cksum "$state/panes/42.json")" ]
[ -z "$(find "$state/panes" -name '*.tmp' -print)" ]

printf '%s\n' 'hooks: ok'
