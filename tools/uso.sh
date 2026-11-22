#!/bin/sh
# uso.sh [config_dir…]: 5h and 7d usage per Claude account from usage-last.json (written by tools/statusline-usage.sh)
[ $# -gt 0 ] || set -- "${CLAUDE_CONFIG_DIR:-$HOME/.claude}"
for d; do
    python3 - "$d" <<'EOF'
import json, sys, time
d = sys.argv[1]
try:
    r = json.load(open(d + "/usage-last.json"))["rate_limits"]
except (OSError, KeyError, ValueError):
    print(f"{d}: sin datos"); sys.exit()
f = lambda k: f"{r[k]['used_percentage']}% (reset {time.strftime('%d-%m %H:%M', time.localtime(r[k]['resets_at']))})"
print(f"{d}: 5h {f('five_hour')} · 7d {f('seven_day')}")
EOF
done
