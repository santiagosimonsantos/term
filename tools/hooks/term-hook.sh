#!/bin/sh

umask 077
agent=${TERM_HOOK_AGENT-claude}
case $agent in
    claude|codex|agy) ;;
    *) exit 0 ;;
esac

tmp=
finish() {
    [ -z "$tmp" ] || rm -f "$tmp"
    [ "$agent" != agy ] || printf '{}\n'
}
trap finish 0
trap 'exit 0' HUP INT TERM

pane=${TERM_PANE-}
case $pane in
    ''|*[!0-9]*) exit 0 ;;
esac
while [ "${pane#0}" != "$pane" ]; do pane=${pane#0}; done
[ -n "$pane" ] || pane=0

if ! command -v jq >/dev/null 2>&1; then
    printf '%s\n' 'term-hook: jq is required' >&2
    exit 0
fi

if [ -n "${TERM_HOOK_STATE_DIR-}" ]; then
    state_dir=$TERM_HOOK_STATE_DIR
else
    case $(uname -s 2>/dev/null) in
        Darwin) state_dir=${HOME-}/Library/Application\ Support/term ;;
        Linux) state_dir=${XDG_STATE_HOME:-${HOME-}/.local/state}/term ;;
        *) exit 0 ;;
    esac
fi

panes_dir=$state_dir/panes
if [ ! -d "$panes_dir" ] && ! mkdir -p "$panes_dir" 2>/dev/null; then
    printf '%s\n' 'term-hook: cannot create state directory' >&2
    exit 0
fi

tmp=$panes_dir/.$pane.$$.tmp
case $0 in
    */*) script_dir=${0%/*} ;;
    *) script_path=$(command -v "$0" 2>/dev/null || printf '%s' "$0") ; script_dir=${script_path%/*} ;;
esac
if [ "$#" -gt 0 ]; then
    payload=$1
else
    payload=$(cat)
fi
cwd=$(printf '%s' "$payload" | jq -r --arg fallback "${PWD-}" 'if (.cwd | type) == "string" and .cwd != "" then .cwd else $fallback end' 2>/dev/null) || {
    printf '%s\n' 'term-hook: cannot parse event' >&2
    exit 0
}
branch=
case $cwd in
    /*) current=$cwd ;;
    *) current=${PWD-}/$cwd ;;
esac
while [ -n "$current" ]; do
    git_dir=
    if [ -f "$current/.git" ]; then
        IFS= read -r pointer < "$current/.git" || pointer=
        case $pointer in
            'gitdir: '*)
                git_dir=${pointer#gitdir: }
                case $git_dir in
                    /*) ;;
                    *) git_dir=$current/$git_dir ;;
                esac
                ;;
        esac
    elif [ -d "$current/.git" ]; then
        git_dir=$current/.git
    fi
    if [ -n "$git_dir" ] && [ -r "$git_dir/HEAD" ]; then
        IFS= read -r head < "$git_dir/HEAD" || head=
        case $head in
            'ref: refs/heads/'*) branch=${head#ref: refs/heads/} ;;
        esac
        break
    fi
    [ "$current" = / ] && break
    current=${current%/*}
    [ -n "$current" ] || current=/
done

account=
if [ "$agent" = claude ] && [ -n "${CLAUDE_CONFIG_DIR-}" ]; then
    account=${CLAUDE_CONFIG_DIR%/}
    account=${account##*/}
fi

previous=$panes_dir/$pane.json
[ -f "$previous" ] || previous=/dev/null
record=$(printf '%s' "$payload" | jq -c \
    --arg pane "$pane" \
    --arg agent "$agent" \
    --arg account "$account" \
    --arg cwd "$cwd" \
    --arg branch "$branch" \
    --slurpfile previous "$previous" \
    -f "$script_dir/term-hook.jq" 2>/dev/null)
status=$?
if [ "$status" -ne 0 ]; then
    printf '%s\n' 'term-hook: cannot parse event' >&2
    exit 0
fi
[ -n "$record" ] || exit 0
if ! printf '%s\n' "$record" > "$tmp" || ! mv -f "$tmp" "$panes_dir/$pane.json" 2>/dev/null; then
    printf '%s\n' 'term-hook: cannot replace state file' >&2
    exit 0
fi
tmp=
exit 0
