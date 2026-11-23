#!/bin/sh
set -eu

usage() {
    printf '%s\n' 'uso: worktrees.sh [--prune]' >&2
}

prune=0
while [ "$#" -gt 0 ]; do
    case $1 in
        --prune) prune=1 ;;
        -h|--help) usage; exit 0 ;;
        *) usage; exit 2 ;;
    esac
    shift
done

if ! git rev-parse --git-common-dir >/dev/null 2>&1; then
    printf '%s\n' 'worktrees: no estás dentro de un repositorio git' >&2
    exit 1
fi

tmp=$(mktemp -d "${TMPDIR:-/tmp}/worktrees.XXXXXX")
cleanup() {
    rm -f "$tmp/porcelain" "$tmp/rows" "$tmp/candidates"
    rmdir "$tmp" 2>/dev/null || true
}
trap cleanup EXIT HUP INT TERM

canon_dir() {
    (CDPATH= cd -P -- "$1" 2>/dev/null && pwd -P) || printf '%s\n' "$1"
}

resolve_state_dir() {
    if [ -n "${TERM_STATE_DIR-}" ]; then
        printf '%s\n' "$TERM_STATE_DIR"
    elif [ -n "${TERM_HOOK_STATE_DIR-}" ]; then
        printf '%s\n' "$TERM_HOOK_STATE_DIR"
    else
        case $(uname -s 2>/dev/null) in
            Darwin) printf '%s\n' "${HOME-}/Library/Application Support/term" ;;
            *) printf '%s\n' "${XDG_STATE_HOME:-${HOME-}/.local/state}/term" ;;
        esac
    fi
}

panes_dir=$(resolve_state_dir)/panes
pane_cwds=""
if [ -d "$panes_dir" ]; then
    if command -v python3 >/dev/null 2>&1; then
        pane_cwds=$(python3 - "$panes_dir" <<'PY'
import glob, json, os, sys
for path in sorted(glob.glob(os.path.join(sys.argv[1], "*.json"))):
    try:
        with open(path, encoding="utf-8") as f:
            data = json.load(f)
    except Exception:
        continue
    if isinstance(data, dict):
        cwd = data.get("cwd")
        if isinstance(cwd, str) and cwd:
            print(os.path.realpath(cwd))
PY
)
    elif command -v jq >/dev/null 2>&1; then
        for f in "$panes_dir"/*.json; do
            [ -f "$f" ] || continue
            cwd=$(jq -r 'if (.cwd | type) == "string" and .cwd != "" then .cwd else empty end' "$f" 2>/dev/null || true)
            [ -n "$cwd" ] || continue
            cwd_real=$(canon_dir "$cwd")
            pane_cwds="${pane_cwds}${cwd_real}
"
        done
    fi
fi

main_ref=""
if git show-ref --verify --quiet refs/heads/main; then
    main_ref=refs/heads/main
elif git show-ref --verify --quiet refs/remotes/origin/main; then
    main_ref=refs/remotes/origin/main
fi

: > "$tmp/rows"
: > "$tmp/candidates"
main_wt=""

process_record() {
    [ -n "$wt_path" ] || return 0
    is_main=0
    if [ -z "$main_wt" ]; then
        is_main=1
        main_wt=$wt_path
    fi
    branch_label=${wt_branch:-"(detached)"}
    [ "$wt_bare" -eq 0 ] || branch_label="(bare)"

    merged=no
    target_ref=
    if [ -n "$wt_branch" ]; then
        target_ref="refs/heads/$wt_branch"
    elif [ -n "$wt_head" ] && [ "$wt_bare" -eq 0 ]; then
        target_ref=$wt_head
    fi
    if [ -n "$main_ref" ] && [ -n "$target_ref" ] && git merge-base --is-ancestor "$target_ref" "$main_ref" 2>/dev/null; then
        merged=si
    fi

    if [ "$wt_bare" -eq 1 ] || [ "$wt_prunable" = si ] || [ ! -d "$wt_path" ]; then
        dirty=-
    elif [ -n "$(git -C "$wt_path" status --porcelain 2>/dev/null || printf 'ERR')" ]; then
        dirty=si
    else
        dirty=no
    fi

    agent=no
    if [ -n "$pane_cwds" ]; then
        wt_real=$(canon_dir "$wt_path")
        while IFS= read -r pcwd; do
            [ -n "$pcwd" ] || continue
            case $wt_real in
                /)
                    agent=si
                    break
                    ;;
                *)
                    case $pcwd in
                        "$wt_real"|"$wt_real"/*)
                            agent=si
                            break
                            ;;
                    esac
                    ;;
            esac
        done <<EOF
$pane_cwds
EOF
    fi

    printf '%s\t%s\t%s\t%s\t%s\t%s\n' "$branch_label" "$merged" "$dirty" "$wt_prunable" "$agent" "$wt_path" >> "$tmp/rows"

    if [ "$is_main" -eq 0 ] && [ "$wt_bare" -eq 0 ] && [ "$wt_prunable" = no ] && [ "$merged" = si ] && [ "$dirty" = no ] && [ "$agent" = no ] && [ "$branch_label" != "main" ]; then
        printf '%s\t%s\n' "$branch_label" "$wt_path" >> "$tmp/candidates"
    fi
}

git -c core.quotePath=false worktree list --porcelain > "$tmp/porcelain"

wt_path=
wt_head=
wt_branch=
wt_bare=0
wt_prunable=no
while IFS= read -r line || [ -n "$line" ]; do
    case $line in
        "")
            process_record
            wt_path=
            wt_head=
            wt_branch=
            wt_bare=0
            wt_prunable=no
            ;;
        worktree\ *) wt_path=${line#worktree } ;;
        HEAD\ *) wt_head=${line#HEAD } ;;
        branch\ refs/heads/*) wt_branch=${line#branch refs/heads/} ;;
        bare) wt_bare=1 ;;
        prunable|prunable\ *) wt_prunable=si ;;
    esac
done < "$tmp/porcelain"
process_record

if [ "$prune" -eq 0 ]; then
    awk -F '\t' '
        NR == 1 { split("RAMA\tMEZCLADO\tSUCIO\tPRUNABLE\tAGENTE\tRUTA", h, "\t"); for (i=1; i<=6; i++) w[i] = length(h[i]) }
        {
            for (i=1; i<=6; i++) { rows[NR, i] = $i; if (length($i) > w[i]) w[i] = length($i) }
            n = NR
        }
        END {
            if (n == 0) exit
            printf "%-*s  %-*s  %-*s  %-*s  %-*s  %s\n", w[1], h[1], w[2], h[2], w[3], h[3], w[4], h[4], w[5], h[5], h[6]
            for (r=1; r<=n; r++)
                printf "%-*s  %-*s  %-*s  %-*s  %-*s  %s\n", w[1], rows[r, 1], w[2], rows[r, 2], w[3], rows[r, 3], w[4], rows[r, 4], w[5], rows[r, 5], rows[r, 6]
        }
    ' "$tmp/rows"
    exit 0
fi

if [ ! -s "$tmp/candidates" ]; then
    printf '%s\n' 'Nada para podar.'
    exit 0
fi
printf '%s\n' 'Se eliminarán los siguientes worktrees (mezclados, limpios y sin agente):'
while IFS='	' read -r c_branch c_path; do
    printf '  - %s (rama: %s)\n' "$c_path" "$c_branch"
done < "$tmp/candidates"
printf '%s' 'Confirmar borrado escribiendo si: '
if ! IFS= read -r reply; then
    reply=
fi
if [ "$reply" != "si" ]; then
    printf '%s\n' 'Cancelado: no se ha borrado nada.'
    exit 0
fi
rc=0
while IFS='	' read -r c_branch c_path; do
    if git worktree remove "$c_path"; then
        if [ "$c_branch" != "(detached)" ] && [ "$c_branch" != "main" ]; then
            if ! git -C "$main_wt" branch -d "$c_branch"; then
                rc=1
            fi
        fi
    else
        rc=1
    fi
done < "$tmp/candidates"
exit "$rc"
