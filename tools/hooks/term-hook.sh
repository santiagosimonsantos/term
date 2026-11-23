#!/bin/sh

umask 077
pane=${TERM_PANE-}
case $pane in
    ''|*[!0-9]*) exit 0 ;;
esac

agent=${TERM_HOOK_AGENT-claude}
case $agent in
    claude|codex|agy) ;;
    *) exit 0 ;;
esac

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
trap 'rm -f "$tmp"' 0
trap 'exit 0' HUP INT TERM

case $0 in
    */*) script_dir=${0%/*} ;;
    *) script_dir=$(command -v "$0") ; script_dir=${script_dir%/*} ;;
esac
cwd=${PWD-}
branch=
current=$cwd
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

parse() {
    jq -c \
        --arg pane "$pane" \
        --arg agent "$agent" \
        --arg account "$account" \
        --arg cwd "$cwd" \
        --arg branch "$branch" \
        -f "$script_dir/term-hook.jq" 2>/dev/null
}
if [ "$#" -gt 0 ]; then
    record=$(printf '%s' "$1" | parse)
else
    record=$(parse)
fi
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
trap - 0
exit 0
