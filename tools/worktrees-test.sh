#!/bin/sh
set -eu

root=$(CDPATH= cd -- "$(dirname "$0")/.." && pwd)
script=$root/tools/worktrees.sh
tmp=$(mktemp -d "${TMPDIR:-/tmp}/worktrees-test.XXXXXX")
cleanup() {
    chmod -R u+rwX "$tmp" 2>/dev/null || true
    rm -rf "$tmp"
}
trap cleanup EXIT HUP INT TERM

repo=$tmp/repo
state=$tmp/state
home=$tmp/home
mkdir -p "$repo" "$state/panes" "$home"

export HOME="$home"
export XDG_STATE_HOME="$tmp/xdg-state"
export TERM_HOOK_STATE_DIR="$state"
unset TERM_SOCKET GIT_DIR GIT_WORK_TREE GIT_COMMON_DIR GIT_INDEX_FILE GIT_PREFIX || true

git -C "$repo" init -q -b main
git -C "$repo" config user.name "Term Test"
git -C "$repo" config user.email "term-test@example.invalid"
printf 'base\n' > "$repo/base.txt"
git -C "$repo" add base.txt
git -C "$repo" commit -q -m "base"

wt_merged="$tmp/wt con espacios"
wt_dirty=$tmp/wt-dirty
wt_unmerged=$tmp/wt-unmerged
wt_agent="$tmp/wt con espacios-agent"
wt_locked=$tmp/wt-locked
wt_prunable=$tmp/wt-prunable
wt_detached="$tmp/wt detached"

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

git -C "$repo" worktree add -q -b feat/locked "$wt_locked" main
git -C "$repo" worktree lock --reason "en uso" "$wt_locked"

git -C "$repo" worktree add -q -b feat/prunable "$wt_prunable" main
rm -rf "$wt_prunable"

git -C "$repo" worktree add -q --detach "$wt_detached" main

table=$(cd "$repo" && sh "$script")
printf '%s\n' "$table" > "$tmp/table.txt"

assert_row() {
    branch=$1
    expected=$2
    line=$(awk -v b="$branch" '
        $1 == b {
            match($0, /^[^ ]+ +[^ ]+ +[^ ]+ +[^ ]+ +[^ ]+ +[^ ]+ +/)
            print $1, $2, $3, $4, $5, $6, substr($0, RLENGTH + 1)
        }
    ' "$tmp/table.txt")
    if [ "$line" != "$expected" ]; then
        printf 'fila inesperada para %s:\n  esperado: %s\n  obtenido: %s\n' "$branch" "$expected" "$line" >&2
        cat "$tmp/table.txt" >&2
        exit 1
    fi
}

assert_row main "main si no no no no $repo"
assert_row feat/merged "feat/merged si no no no no $wt_merged"
assert_row feat/dirty "feat/dirty si si no no no $wt_dirty"
assert_row feat/unmerged "feat/unmerged no no no no no $wt_unmerged"
assert_row feat/agent "feat/agent si no no no si $wt_agent"
assert_row feat/locked "feat/locked si no si no no $wt_locked"
assert_row feat/prunable "feat/prunable si - no si no $wt_prunable"
assert_row "(detached)" "(detached) si no no no no $wt_detached"

empty_out=$(cd "$repo" && printf '\n' | sh "$script" --prune)
case $empty_out in
    *"$wt_merged"*) ;;
    *) printf 'faltó listar wt_merged en --prune\n' >&2; exit 1 ;;
esac
case $empty_out in
    *"$wt_detached"*) ;;
    *) printf 'faltó listar wt_detached en --prune\n' >&2; exit 1 ;;
esac
case $empty_out in
    *"$wt_dirty"*|*"$wt_unmerged"*|*"$wt_agent"*|*"$wt_locked"*|*"$repo"*)
        printf 'se propuso un worktree protegido en --prune:\n%s\n' "$empty_out" >&2
        exit 1
        ;;
esac
[ -d "$wt_merged" ]
[ -d "$wt_detached" ]

for ans in "no" "sí" "SI"; do
    out=$(cd "$repo" && printf '%s\n' "$ans" | sh "$script" --prune)
    case $out in
        *"Cancelado"*) ;;
        *) printf 'faltó cancelación con %s\n' "$ans" >&2; exit 1 ;;
    esac
    [ -d "$wt_merged" ]
    [ -d "$wt_detached" ]
    git -C "$repo" show-ref --verify --quiet refs/heads/feat/merged
done

closed_out=$(cd "$repo" && sh "$script" --prune < /dev/null)
case $closed_out in
    *"Cancelado"*) ;;
    *) printf 'faltó cancelación con stdin cerrado\n' >&2; exit 1 ;;
esac
[ -d "$wt_merged" ]
[ -d "$wt_detached" ]
git -C "$repo" show-ref --verify --quiet refs/heads/feat/merged

no_reader_bin=$tmp/no-reader-bin
mkdir -p "$no_reader_bin"
for tool in sh git awk rm rmdir mktemp uname dirname basename grep; do
    tool_path=$(command -v "$tool" || true)
    [ -n "$tool_path" ] || continue
    ln -sf "$tool_path" "$no_reader_bin/$tool"
done
if (cd "$repo" && PATH="$no_reader_bin" sh "$script" --prune < /dev/null > "$tmp/noreader.out" 2> "$tmp/noreader.err"); then
    printf 'se esperaba aborto sin python3 ni jq con panes/\n' >&2
    exit 1
fi
[ -s "$tmp/noreader.err" ]
[ -d "$wt_merged" ]
[ -d "$wt_detached" ]

printf '{broken json\n' > "$state/panes/broken.json"
if (cd "$repo" && sh "$script" --prune < /dev/null > "$tmp/broken.out" 2> "$tmp/broken.err"); then
    printf 'se esperaba aborto con JSON ilegible en panes/\n' >&2
    exit 1
fi
[ -s "$tmp/broken.err" ]
[ -d "$wt_merged" ]
rm -f "$state/panes/broken.json"

(cd "$repo" && printf 'si\n' | sh "$script" --prune > "$tmp/prune.out")
[ ! -e "$wt_merged" ]
[ ! -e "$wt_detached" ]
! git -C "$repo" show-ref --verify --quiet refs/heads/feat/merged

[ -d "$repo" ]
[ -d "$wt_dirty" ]
[ -d "$wt_unmerged" ]
[ -d "$wt_agent" ]
[ -d "$wt_locked" ]
git -C "$repo" show-ref --verify --quiet refs/heads/main
git -C "$repo" show-ref --verify --quiet refs/heads/feat/dirty
git -C "$repo" show-ref --verify --quiet refs/heads/feat/unmerged
git -C "$repo" show-ref --verify --quiet refs/heads/feat/agent
git -C "$repo" show-ref --verify --quiet refs/heads/feat/locked

wt_race=$tmp/wt-race
git -C "$repo" worktree add -q -b feat/race "$wt_race" main
mkfifo "$tmp/fifo"
: > "$tmp/race.out"
(
    until grep -q 'Confirmar borrado' "$tmp/race.out" 2>/dev/null; do
        sleep 0.05
    done
    printf '{"pane":99,"agent":"claude","state":"working","cwd":"%s"}\n' "$wt_race" > "$state/panes/99.json"
    printf 'si\n'
) > "$tmp/fifo" &
writer_pid=$!
(cd "$repo" && sh "$script" --prune < "$tmp/fifo" > "$tmp/race.out" 2> "$tmp/race.err")
wait "$writer_pid"
[ -d "$wt_race" ]
git -C "$repo" show-ref --verify --quiet refs/heads/feat/race
grep -q 'Saltando' "$tmp/race.err"

rm -f "$state/panes/99.json"
git -C "$repo" worktree remove "$wt_race"
git -C "$repo" branch -d -q feat/race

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
