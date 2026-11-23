#!/bin/sh
set -eu

root=$(CDPATH= cd "$(dirname "$0")/.." && pwd)
script=$root/tools/enjambre.sh
tmp=$(mktemp -d "${TMPDIR:-/tmp}/enjambre-test.XXXXXX")
tmp=$(CDPATH= cd -P -- "$tmp" && pwd -P)
trap 'rm -rf "$tmp"' EXIT HUP INT TERM

repo=$tmp/repo
wt_a=$tmp/wt-a
wt_b=$tmp/wt-b
outside=$tmp/outside
state=$tmp/state
missing_state=$tmp/no-state

mkdir -p "$repo" "$outside"
git -C "$repo" init -q -b main
git -C "$repo" config user.name test
git -C "$repo" config user.email test@example.com
printf 'init\n' > "$repo/README"
git -C "$repo" add README
git -C "$repo" commit -q -m "init"
git -C "$repo" worktree add -q -b feat/a "$wt_a"
git -C "$repo" worktree add -q -b feat/b "$wt_b"
mkdir -p "$wt_a/sub"

out_empty=$(cd "$repo" && HOME="$tmp/fake-home" TERM_HOOK_STATE_DIR="$missing_state" sh "$script")
[ ! -e "$missing_state" ]
printf '%s\n' "$out_empty" | grep -q 'Worktrees sin agente:'
printf '%s\n' "$out_empty" | grep -q "main ($repo)"
printf '%s\n' "$out_empty" | grep -q "feat/a ($wt_a)"
printf '%s\n' "$out_empty" | grep -q "feat/b ($wt_b)"
if printf '%s\n' "$out_empty" | grep -q '^| '; then
    printf '%s\n' 'unexpected table without state files' >&2
    exit 1
fi

mkdir -p "$state/panes"
cat > "$state/panes/1.json" <<JSON
{"pane":1,"agent":"claude","account":"cuenta-1","state":"working","cwd":"$wt_a","since":100}
JSON
cat > "$state/panes/2.json" <<JSON
{"pane":2,"agent":"codex","state":"waiting","cwd":"$wt_a/sub","since":200}
JSON
cat > "$state/panes/3.json" <<JSON
{"pane":3,"agent":"agy","state":"done","cwd":"$outside","since":300}
JSON
cat > "$state/panes/4.json" <<JSON
{broken
JSON

before_state=$(ls -1 "$state/panes" | sort)
out_full=$(cd "$repo" && HOME="$tmp/fake-home" TERM_HOOK_STATE_DIR="$state" sh "$script")
after_state=$(ls -1 "$state/panes" | sort)
[ "$before_state" = "$after_state" ]
[ -z "$(git -C "$repo" status --porcelain)" ]

printf '%s\n' "$out_full" | grep -qF '| agente | cuenta | panel | estado | rama | worktree |'
printf '%s\n' "$out_full" | grep -qF "| claude | cuenta-1 | 1 | working | feat/a | $wt_a |"
printf '%s\n' "$out_full" | grep -qF "| codex | - | 2 | waiting | feat/a | $wt_a |"
if printf '%s\n' "$out_full" | grep -q "$outside"; then
    printf '%s\n' 'outside panel should be ignored' >&2
    exit 1
fi

unused_block=$(printf '%s\n' "$out_full" | sed -n '/^Worktrees sin agente:/,$p')
printf '%s\n' "$unused_block" | grep -qF "main ($repo)"
printf '%s\n' "$unused_block" | grep -qF "feat/b ($wt_b)"
if printf '%s\n' "$unused_block" | grep -qF "$wt_a"; then
    printf '%s\n' 'used worktree should not appear in unused list' >&2
    exit 1
fi

out_md=$(cd "$wt_b" && HOME="$tmp/fake-home" TERM_HOOK_STATE_DIR="$state" sh "$script" --md)
printf '%s\n' "$out_md" | grep -qF '| agente | cuenta | panel | estado | rama | worktree |'
printf '%s\n' "$out_md" | grep -qF "| claude | cuenta-1 | 1 | working | feat/a | $wt_a |"
if printf '%s\n' "$out_md" | grep -q 'Worktrees sin agente:'; then
    printf '%s\n' '--md must omit unused worktrees section' >&2
    exit 1
fi

printf '%s\n' 'enjambre: ok'
