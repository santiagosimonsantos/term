#!/bin/sh
# uso.sh [config_dir…]: 5h and 7d usage per Claude account (usage-last.json, tools/statusline-usage.sh) and agy quota pools (tools/agy-statusline.sh)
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
python3 - "${XDG_RUNTIME_DIR:-/tmp}/agy-quota.json" <<'EOF'
import json, os, sys, time
p = sys.argv[1]
try:
    q = json.load(open(p))["quota"]
except (OSError, KeyError, ValueError):
    print("agy: sin datos"); sys.exit()
age = int((time.time() - os.path.getmtime(p)) / 60)
print("agy: " + " · ".join(f"{k} {round((1 - v.get('remaining_fraction', 0)) * 100)}%" for k, v in q.items()) + f" (hace {age} min)")
EOF
