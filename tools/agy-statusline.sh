#!/bin/sh
# statusLine of agy: keeps the last payload in $XDG_RUNTIME_DIR/agy-quota.json and prints used % per quota pool
out="${XDG_RUNTIME_DIR:-/tmp}/agy-quota.json"
payload=$(cat)
printf '%s\n' "$payload" > "$out.tmp" && mv "$out.tmp" "$out"
printf '%s\n' "$payload" | python3 -c '
import json, sys
q = json.load(sys.stdin).get("quota") or {}
used = lambda v: round((1 - v.get("remaining_fraction", 0)) * 100)
print(" · ".join(f"{k} {used(v)}%" for k, v in q.items()))' 2>/dev/null || true
