#!/bin/sh
set -eu

root=$(CDPATH= cd "$(dirname "$0")/../.." && pwd)
tmp=$(mktemp -d "${TMPDIR:-/tmp}/term-hook.XXXXXX")
trap 'rm -rf "$tmp"' EXIT HUP INT TERM
script=$root/tools/hooks/term-hook.sh
state=$tmp/state
account=$tmp/claude-account
mkdir -p "$account" "$tmp/project/.git" "$tmp/empty-path"
printf '%s\n' 'ref: refs/heads/payload-branch' > "$tmp/project/.git/HEAD"
printf '%s\n' '{"hooks":{}}' > "$account/settings.json"

TERM_HOOK_STATE_DIR=$state TERM_PANE= "$script" <<'JSON'
{"hook_event_name":"SessionStart"}
JSON
[ ! -e "$state/panes" ]

TERM_HOOK_STATE_DIR=$state TERM_PANE=45 "$script" <<'JSON'
{"hook_event_name":"SessionStart"}
JSON
python3 - "$state/panes/45.json" "$root" <<'PY'
import json, sys
with open(sys.argv[1], encoding="utf-8") as f:
    data = json.load(f)
assert data["cwd"] == sys.argv[2]
assert isinstance(data["branch"], str)
PY

CLAUDE_CONFIG_DIR=$account TERM_HOOK_STATE_DIR=$state TERM_PANE=00041 "$script" <<JSON
{"hook_event_name":"SessionStart","cwd":"$tmp/project","model":"claude-sonnet"}
JSON
python3 - "$state/panes/41.json" <<'PY'
import json, sys
with open(sys.argv[1], encoding="utf-8") as f:
    data = json.load(f)
assert data["pane"] == 41
assert data["agent"] == "claude"
assert data["account"] == "claude-account"
assert data["model"] == "claude-sonnet"
assert data["state"] == "working"
assert data["cwd"].endswith("/project")
assert data["branch"] == "payload-branch"
assert isinstance(data["since"], int)
assert "effort" not in data
assert "context_pct" not in data
PY
cp "$state/panes/41.json" "$tmp/working.json"

TERM_HOOK_STATE_DIR=$state TERM_PANE=41 "$script" <<'JSON'
{"hook_event_name":"PreToolUse","cwd":"/tmp/elsewhere"}
JSON
python3 - "$state/panes/41.json" "$tmp/working.json" <<'PY'
import json, sys
with open(sys.argv[1], encoding="utf-8") as f:
    current = json.load(f)
with open(sys.argv[2], encoding="utf-8") as f:
    previous = json.load(f)
assert current["since"] == previous["since"]
assert current["cwd"] == "/tmp/elsewhere"
PY

python3 - "$state/panes/41.json" <<'PY'
import json, sys
with open(sys.argv[1], encoding="utf-8") as f:
    data = json.load(f)
data["since"] = 1
with open(sys.argv[1], "w", encoding="utf-8") as f:
    json.dump(data, f)
PY
TERM_HOOK_STATE_DIR=$state TERM_PANE=41 "$script" <<'JSON'
{"hook_event_name":"Notification"}
JSON
python3 - "$state/panes/41.json" <<'PY'
import json, sys
with open(sys.argv[1], encoding="utf-8") as f:
    data = json.load(f)
assert data["state"] == "waiting"
assert data["since"] != 1
PY

TERM_HOOK_STATE_DIR=$state TERM_PANE=41 "$script" <<'JSON'
{"hook_event_name":"PostToolUseFailure"}
JSON
python3 - "$state/panes/41.json" <<'PY'
import json, sys
with open(sys.argv[1], encoding="utf-8") as f:
    assert json.load(f)["state"] == "error"
PY

TERM_HOOK_STATE_DIR=$state TERM_PANE=41 "$script" <<'JSON'
{"hook_event_name":"Stop"}
JSON
cp "$state/panes/41.json" "$tmp/done.json"
TERM_HOOK_STATE_DIR=$state TERM_PANE=41 "$script" <<'JSON'
{"hook_event_name":"SessionEnd"}
JSON
python3 - "$state/panes/41.json" "$tmp/done.json" <<'PY'
import json, sys
with open(sys.argv[1], encoding="utf-8") as f:
    current = json.load(f)
with open(sys.argv[2], encoding="utf-8") as f:
    previous = json.load(f)
assert current["state"] == "done"
assert current["since"] == previous["since"]
PY

before=$(cksum "$state/panes/41.json")
TERM_HOOK_STATE_DIR=$state TERM_PANE=41 "$script" <<'JSON'
{"hook_event_name":"SubagentStop"}
JSON
[ "$before" = "$(cksum "$state/panes/41.json")" ]
TERM_HOOK_STATE_DIR=$state TERM_PANE=41 "$script" </dev/null
[ "$before" = "$(cksum "$state/panes/41.json")" ]

TERM_HOOK_STATE_DIR=$state TERM_HOOK_AGENT=codex TERM_PANE=42 "$script" '{"type":"agent-turn-complete","model":"gpt-test"}'
python3 - "$state/panes/42.json" <<'PY'
import json, sys
with open(sys.argv[1], encoding="utf-8") as f:
    data = json.load(f)
assert data["agent"] == "codex"
assert data["state"] == "done"
assert data["model"] == "gpt-test"
assert "account" not in data
assert "effort" not in data
assert "context_pct" not in data
PY

agy_output=$(TERM_HOOK_STATE_DIR=$state TERM_HOOK_AGENT=agy TERM_PANE=43 "$script" <<JSON
{"hookEventName":"SessionStart","modelName":"agy-model","cwd":"$tmp/project"}
JSON
)
[ "$agy_output" = '{}' ]
python3 - "$state/panes/43.json" <<'PY'
import json, sys
with open(sys.argv[1], encoding="utf-8") as f:
    data = json.load(f)
assert data["agent"] == "agy"
assert data["state"] == "working"
assert data["model"] == "agy-model"
assert data["branch"] == "payload-branch"
assert data["cwd"].endswith("/project")
PY

agy_output=$(TERM_HOOK_STATE_DIR=$state TERM_HOOK_AGENT=agy TERM_PANE=43 "$script" <<'JSON'
{"hookEventName":"PreToolUse"}
JSON
)
[ "$agy_output" = '{}' ]
python3 - "$state/panes/43.json" <<'PY'
import json, sys
with open(sys.argv[1], encoding="utf-8") as f:
    assert json.load(f)["state"] == "working"
PY
TERM_HOOK_STATE_DIR=$state TERM_HOOK_AGENT=agy TERM_PANE=43 "$script" <<'JSON' > "$tmp/agy-stop.out"
{"hookEventName":"Stop","fullyIdle":true}
JSON
[ "$(cat "$tmp/agy-stop.out")" = '{}' ]
python3 - "$state/panes/43.json" <<'PY'
import json, sys
with open(sys.argv[1], encoding="utf-8") as f:
    assert json.load(f)["state"] == "done"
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
TERM_HOOK_STATE_DIR=$state TERM_PANE=44 PATH=$tmp/empty-path "$script" 2> "$tmp/no-jq.stderr" <<'JSON'
{"hook_event_name":"SessionStart"}
JSON
[ ! -e "$state/panes/44.json" ]
[ -s "$tmp/no-jq.stderr" ]
[ -z "$(find "$state/panes" -name '*.tmp' -print)" ]

printf '%s\n' 'hooks: ok'
