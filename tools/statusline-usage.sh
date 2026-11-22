#!/bin/sh
# statusLine of Claude Code: keeps the last payload with rate_limits in $CLAUDE_CONFIG_DIR/usage-last.json, then runs $STATUSLINE_NEXT if set
p=$(cat)
d=${CLAUDE_CONFIG_DIR:-$HOME/.claude}
case "$p" in *'"rate_limits"'*) printf '%s\n' "$p" > "$d/usage-last.json.tmp" && mv "$d/usage-last.json.tmp" "$d/usage-last.json" ;; esac
[ -n "${STATUSLINE_NEXT:-}" ] && printf '%s\n' "$p" | /bin/sh -c "$STATUSLINE_NEXT"
exit 0
