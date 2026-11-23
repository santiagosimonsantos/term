#!/bin/sh
set -eu

md_only=0
while [ "$#" -gt 0 ]; do
    case $1 in
        --md) md_only=1 ;;
        -h|--help)
            printf '%s\n' 'uso: enjambre.sh [--md]'
            exit 0
            ;;
        *)
            printf 'enjambre: opcion desconocida: %s\n' "$1" >&2
            exit 2
            ;;
    esac
    shift
done

if ! command -v jq >/dev/null 2>&1; then
    printf '%s\n' 'enjambre: se requiere jq' >&2
    exit 1
fi

if ! git rev-parse --is-inside-work-tree >/dev/null 2>&1; then
    printf '%s\n' 'enjambre: no estas dentro de un repositorio git' >&2
    exit 1
fi

if [ -n "${TERM_HOOK_STATE_DIR-}" ]; then
    state_dir=$TERM_HOOK_STATE_DIR
else
    case $(uname -s 2>/dev/null) in
        Darwin) state_dir=${HOME-}/Library/Application\ Support/term ;;
        Linux) state_dir=${XDG_STATE_HOME:-${HOME-}/.local/state}/term ;;
        *)
            printf '%s\n' 'enjambre: sistema no soportado' >&2
            exit 1
            ;;
    esac
fi

resolve_dir() {
    if [ -d "$1" ]; then
        (CDPATH= cd -P -- "$1" 2>/dev/null && pwd -P) || printf '%s' "$1"
    else
        printf '%s' "${1%/}"
    fi
}

worktrees_json=$(
    wt_path=
    wt_branch=
    wt_bare=0
    emit_wt() {
        [ -n "$wt_path" ] || return 0
        [ "$wt_bare" -eq 0 ] || return 0
        wt_real=$(resolve_dir "$wt_path")
        jq -cn \
            --arg path "${wt_path%/}" \
            --arg real "${wt_real%/}" \
            --arg branch "${wt_branch:-"(detached)"}" \
            '{path: $path, real: $real, branch: $branch}'
    }
    git worktree list --porcelain | while IFS= read -r line || [ -n "$line" ]; do
        case $line in
            '')
                emit_wt
                wt_path=
                wt_branch=
                wt_bare=0
                ;;
            'worktree '*) wt_path=${line#worktree } ;;
            'branch refs/heads/'*) wt_branch=${line#branch refs/heads/} ;;
            'branch '*) wt_branch=${line#branch } ;;
            'detached') wt_branch='(detached)' ;;
            'bare') wt_bare=1 ;;
        esac
    done
    emit_wt
)

panes_dir=$state_dir/panes
panels_json=
if [ -d "$panes_dir" ]; then
    panels_json=$(
        for f in "$panes_dir"/*.json; do
            [ -f "$f" ] || continue
            raw=$(jq -c 'select(type == "object" and (.pane != null) and (.cwd | type == "string") and .cwd != "")' "$f" 2>/dev/null || true)
            [ -n "$raw" ] || continue
            cwd=$(printf '%s\n' "$raw" | jq -r '.cwd')
            real_cwd=$(resolve_dir "$cwd")
            printf '%s\n' "$raw" | jq -c --arg real "${real_cwd%/}" '. + {real_cwd: $real}'
        done
    )
fi

{
    printf '%s\n' "$worktrees_json" | jq -sc '{kind: "worktrees", items: .}'
    printf '%s\n' "$panels_json" | jq -sc '{kind: "panels", items: .}'
} | jq -rs --argjson md_only "$md_only" '
    def esc: tostring | gsub("\\|"; "\\|");
    def under($base; $p):
        ($base != "" and ($p == $base or ($p | startswith($base + "/"))));
    def match_wt($wts; $panel):
        ($panel.cwd | sub("/+$"; "")) as $cwd
        | ($panel.real_cwd) as $rcwd
        | [ $wts[] | select(under(.path; $cwd) or under(.real; $rcwd)) ]
        | sort_by(.path | length)
        | last // null;

    (map(select(.kind == "worktrees") | .items) | add // []) as $wts
    | (map(select(.kind == "panels") | .items) | add // []) as $panels
    | [
        $panels[]
        | . as $p
        | match_wt($wts; $p) as $wt
        | select($wt != null)
        | {
            agent: (if ($p.agent // "") == "" then "-" else $p.agent end),
            account: (if ($p.account // "") == "" then "-" else $p.account end),
            pane: $p.pane,
            state: (if ($p.state // "") == "" then "-" else $p.state end),
            branch: $wt.branch,
            worktree: $wt.path
          }
      ]
    | sort_by((.pane | tostring | tonumber? // 0), .worktree, .agent) as $rows
    | ($rows | map(.worktree) | unique) as $used
    | [ $wts[] | select(.path as $w | ($used | index($w)) == null) ] as $unused
    | (
        if ($rows | length) > 0 or $md_only == 1 then
            [
                "| agente | cuenta | panel | estado | rama | worktree |",
                "|---|---|---|---|---|---|",
                ($rows[] | "| \(.agent | esc) | \(.account | esc) | \(.pane | esc) | \(.state | esc) | \(.branch | esc) | \(.worktree | esc) |")
            ]
        else
            []
        end
      ) as $table
    | (
        if $md_only == 0 and ($unused | length) > 0 then
            (if ($table | length) > 0 then [""] else [] end)
            + ["Worktrees sin agente:"]
            + [$unused[] | "- \(.branch) (\(.path))"]
        elif $md_only == 0 and ($rows | length) == 0 then
            ["Worktrees sin agente:", "(ninguno)"]
        else
            []
        end
      ) as $tail
    | ($table + $tail)[]
'
