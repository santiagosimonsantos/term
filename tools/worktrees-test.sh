#!/bin/sh
set -eu

root=$(CDPATH= cd -- "$(dirname "$0")/.." && pwd)
script=$root/tools/worktrees.sh
tmp=$(mktemp -d "${TMPDIR:-/tmp}/worktrees-test.XXXXXX")
trap 'rm -rf "$tmp"' EXIT HUP INT TERM

repo=$tmp/repo
state=$tmp/state
home=$tmp/home
mkdir -p "$repo" "$state/panes" "$home"

export HOME="$home"
export XDG_STATE_HOME="$tmp/xdg-state"
export TERM_HOOK_STATE_DIR="$state"
unset TERM_STATE_DIR TERM_SOCKET GIT_DIR GIT_WORK_TREE GIT_COMMON_DIR GIT_INDEX_FILE GIT_PREFIX || true

git -C "$repo" init -q -b main
git -C "$repo" config user.name "Term Test"
git -C "$repo" config user.email "term-test@example.invalid"
printf 'base\n' > "$repo/base.txt"
git -C "$repo" add base.txt
git -C "$repo" commit -q -m "base"

wt_merged=$tmp/wt-merged
wt_dirty=$tmp/wt-dirty
wt_unmerged=$tmp/wt-unmerged
wt_agent=$tmp/wt-merged-agent
wt_prunable=$tmp/wt-prunable

git -C "$repo" worktree add -q -b feat/merged "$wt_merged" main
git -C "$repo" worktree add -q -b feat/dirty "$wt_dirty" main
printf 'untracked\n' > "$wt_dirty/dirty.txt"

git -C "$repo" worktree add -q -b feat/unmerged "$wt_unmerged" main
printf 'ahead\n' > "$wt_unmerged/unmerged.txt"
git -C "$wt_unmerged" add unmerged.txt
git -C "$wt_unmerged" commit -q -m "unmerged change"

git -C "$repo" worktree add -q -b feat/agent "$wt_agent" main
mkdir -p "$wt_agent/sub/dir"
printf '{"pane":7,"agent":"claude","state":"working","cwd":"%s"}\n' "$wt_agent/sub/dir" > "$state/panes/7.json"

git -C "$repo" worktree add -q -b feat/prunable "$wt_prunable" main
rm -rf "$wt_prunable"

printf '{broken json\n' > "$state/panes/broken.json"

table=$(cd "$repo" && sh "$script")
printf '%s\n' "$table" > "$tmp/table.txt"

assert_row() {
    branch=$1
    expected=$2
    line=$(awk -v b="$branch" '$1 == b { print $1, $2, $3, $4, $5, $6 }' "$tmp/table.txt")
    if [ "$line" != "$expected" ]; then
        printf 'fila inesperada para %s:\n  esperado: %s\n  obtenido: %s\n' "$branch" "$expected" "$line" >&2
        cat "$tmp/table.txt" >&2
        exit 1
    fi
}

assert_row main "main si no no no $repo"
assert_row feat/merged "feat/merged si no no no $wt_merged"
assert_row feat/dirty "feat/dirty si si no no $wt_dirty"
assert_row feat/unmerged "feat/unmerged no no no no $wt_unmerged"
assert_row feat/agent "feat/agent si no no si $wt_agent"
assert_row feat/prunable "feat/prunable si - si no $wt_prunable"

empty_out=$(cd "$repo" && printf '\n' | sh "$script" --prune)
case $empty_out in
    *"$wt_merged"*) ;;
    *) printf 'faltó listar el candidato en --prune (entrada vacía)\n' >&2; exit 1 ;;
esac
case $empty_out in
    *"$wt_dirty"*|*"$wt_unmerged"*|*"$wt_agent"*|*"$repo"*)
        printf 'se propuso un worktree protegido en --prune:\n%s\n' "$empty_out" >&2
        exit 1
        ;;
esac
[ -d "$wt_merged" ]
git -C "$repo" show-ref --verify --quiet refs/heads/feat/merged

no_out=$(cd "$repo" && printf 'no\n' | sh "$script" --prune)
case $no_out in
    *"Cancelado"*) ;;
    *) printf 'faltó cancelación con no\n' >&2; exit 1 ;;
esac
[ -d "$wt_merged" ]
git -C "$repo" show-ref --verify --quiet refs/heads/feat/merged

(cd "$repo" && printf 'si\n' | sh "$script" --prune > "$tmp/prune.out")
[ ! -e "$wt_merged" ]
! git -C "$repo" show-ref --verify --quiet refs/heads/feat/merged

[ -d "$repo" ]
[ -d "$wt_dirty" ]
[ -d "$wt_unmerged" ]
[ -d "$wt_agent" ]
git -C "$repo" show-ref --verify --quiet refs/heads/main
git -C "$repo" show-ref --verify --quiet refs/heads/feat/dirty
git -C "$repo" show-ref --verify --quiet refs/heads/feat/unmerged
git -C "$repo" show-ref --verify --quiet refs/heads/feat/agent

after_out=$(cd "$repo" && sh "$script" --prune)
case $after_out in
    *"Nada para podar."*) ;;
    *) printf 'se esperaba Nada para podar tras limpiar:\n%s\n' "$after_out" >&2; exit 1 ;;
esac

if grep -Eq -- '--force|-D|rm -rf' "$script"; then
    printf 'worktrees.sh contiene flags o borrados prohibidos\n' >&2
    exit 1
fi

printf '%s\n' 'worktrees: ok'
