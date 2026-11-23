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
    rm -f "$tmp/porcelain" "$tmp/recheck" "$tmp/rows" "$tmp/candidates"
    rmdir "$tmp" 2>/dev/null || true
}
trap cleanup EXIT HUP INT TERM

canon_dir() {
    (CDPATH= cd -P -- "$1" 2>/dev/null && pwd -P) || printf '%s\n' "$1"
}

resolve_state_dir() {
    if [ -n "${TERM_HOOK_STATE_DIR-}" ]; then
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
pane_readable=1

load_pane_cwds() {
    pane_cwds=""
    pane_readable=1
    [ -d "$panes_dir" ] || return 0
    if [ ! -r "$panes_dir" ] || [ ! -x "$panes_dir" ]; then
        pane_readable=0
        printf '%s\n' "worktrees: no se puede leer $panes_dir" >&2
        return 1
    fi
    has_panes=0
    for f in "$panes_dir"/*.json; do
        if [ -e "$f" ]; then
            has_panes=1
            break
        fi
    done
    [ "$has_panes" -eq 1 ] || return 0
    if command -v python3 >/dev/null 2>&1; then
        if ! pane_cwds=$(python3 - "$panes_dir" <<'PY'
import glob, json, os, sys
for path in sorted(glob.glob(os.path.join(sys.argv[1], "*.json"))):
    with open(path, encoding="utf-8") as f:
        data = json.load(f)
    if isinstance(data, dict):
        cwd = data.get("cwd")
        if isinstance(cwd, str) and cwd:
            print(os.path.realpath(cwd))
PY
); then
            pane_cwds=""
            pane_readable=0
            printf '%s\n' "worktrees: error al leer los ficheros de $panes_dir con python3" >&2
            return 1
        fi
        return 0
    fi
    if command -v jq >/dev/null 2>&1; then
        for f in "$panes_dir"/*.json; do
            [ -e "$f" ] || continue
            if [ ! -r "$f" ] || ! cwd=$(jq -r 'if type == "object" and (.cwd | type) == "string" and .cwd != "" then .cwd else empty end' "$f"); then
                pane_cwds=""
                pane_readable=0
                printf '%s\n' "worktrees: error al leer $f con jq" >&2
                return 1
            fi
            [ -n "$cwd" ] || continue
            cwd_real=$(canon_dir "$cwd")
            pane_cwds="${pane_cwds}${cwd_real}
"
        done
        return 0
    fi
    pane_readable=0
    printf '%s\n' "worktrees: $panes_dir tiene ficheros pero falta python3 y jq para leerlos" >&2
    return 1
}

main_ref=""
if git show-ref --verify --quiet refs/heads/main; then
    main_ref=refs/heads/main
elif git show-ref --verify --quiet refs/remotes/origin/main; then
    main_ref=refs/remotes/origin/main
fi

check_merged() {
    target_ref=
    if [ -n "$1" ]; then
        target_ref="refs/heads/$1"
    elif [ -n "$2" ]; then
        target_ref=$2
    fi
    if [ -n "$main_ref" ] && [ -n "$target_ref" ] && git merge-base --is-ancestor "$target_ref" "$main_ref" 2>/dev/null; then
        printf '%s\n' si
    else
        printf '%s\n' no
    fi
}

check_dirty() {
    if [ "$2" -eq 1 ] || [ "$3" = si ] || [ ! -d "$1" ]; then
        printf '%s\n' -
    elif [ -n "$(git -C "$1" status --porcelain 2>/dev/null || printf 'ERR')" ]; then
        printf '%s\n' si
    else
        printf '%s\n' no
    fi
}

check_agent() {
    if [ "$pane_readable" -eq 0 ]; then
        printf '%s\n' '?'
        return 0
    fi
    [ -n "$pane_cwds" ] || { printf '%s\n' no; return 0; }
    wt_real=$(canon_dir "$1")
    while IFS= read -r pcwd; do
        [ -n "$pcwd" ] || continue
        case $wt_real in
            /)
                printf '%s\n' si
                return 0
                ;;
            *)
                case $pcwd in
                    "$wt_real"|"$wt_real"/*)
                        printf '%s\n' si
                        return 0
                        ;;
                esac
                ;;
        esac
    done <<EOF
$pane_cwds
EOF
    printf '%s\n' no
}

parse_porcelain() {
    pfile=$1
    handler=$2
    wt_path=
    wt_head=
    wt_branch=
    wt_bare=0
    wt_locked=no
    wt_prunable=no
    wt_index=0
    while IFS= read -r line || [ -n "$line" ]; do
        case $line in
            "")
                if [ -n "$wt_path" ]; then
                    wt_index=$((wt_index + 1))
                    "$handler"
                fi
                wt_path=
                wt_head=
                wt_branch=
                wt_bare=0
                wt_locked=no
                wt_prunable=no
                ;;
            worktree\ *) wt_path=${line#worktree } ;;
            HEAD\ *) wt_head=${line#HEAD } ;;
            branch\ refs/heads/*) wt_branch=${line#branch refs/heads/} ;;
            bare) wt_bare=1 ;;
            locked|locked\ *) wt_locked=si ;;
            prunable|prunable\ *) wt_prunable=si ;;
        esac
    done < "$pfile"
    if [ -n "$wt_path" ]; then
        wt_index=$((wt_index + 1))
        "$handler"
    fi
}

is_candidate() {
    [ "$1" -eq 0 ] && [ "$2" -eq 0 ] && [ "$3" = no ] && [ "$4" = no ] && [ "$5" = si ] && [ "$6" = no ] && [ "$7" = no ] && [ "$8" != "main" ]
}

if ! load_pane_cwds && [ "$prune" -eq 1 ]; then
    exit 1
fi

: > "$tmp/rows"
: > "$tmp/candidates"
main_wt=""

collect_row() {
    is_main=0
    if [ "$wt_index" -eq 1 ]; then
        is_main=1
        main_wt=$wt_path
    fi
    branch_label=${wt_branch:-"(detached)"}
    [ "$wt_bare" -eq 0 ] || branch_label="(bare)"

    if [ "$wt_bare" -eq 1 ]; then
        merged=no
    else
        merged=$(check_merged "$wt_branch" "$wt_head")
    fi
    dirty=$(check_dirty "$wt_path" "$wt_bare" "$wt_prunable")
    agent=$(check_agent "$wt_path")

    printf '%s\t%s\t%s\t%s\t%s\t%s\t%s\n' "$branch_label" "$merged" "$dirty" "$wt_locked" "$wt_prunable" "$agent" "$wt_path" >> "$tmp/rows"

    if is_candidate "$is_main" "$wt_bare" "$wt_locked" "$wt_prunable" "$merged" "$dirty" "$agent" "$branch_label"; then
        printf '%s\t%s\n' "$branch_label" "$wt_path" >> "$tmp/candidates"
    fi
}

git -c core.quotePath=false worktree list --porcelain > "$tmp/porcelain"
parse_porcelain "$tmp/porcelain" collect_row

if [ "$prune" -eq 0 ]; then
    awk -F '\t' '
        NR == 1 { split("RAMA\tMEZCLADO\tSUCIO\tBLOQUEADO\tPRUNABLE\tAGENTE\tRUTA", h, "\t"); for (i=1; i<=7; i++) w[i] = length(h[i]) }
        {
            for (i=1; i<=7; i++) { rows[NR, i] = $i; if (length($i) > w[i]) w[i] = length($i) }
            n = NR
        }
        END {
            if (n == 0) exit
            printf "%-*s  %-*s  %-*s  %-*s  %-*s  %-*s  %s\n", w[1], h[1], w[2], h[2], w[3], h[3], w[4], h[4], w[5], h[5], w[6], h[6], h[7]
            for (r=1; r<=n; r++)
                printf "%-*s  %-*s  %-*s  %-*s  %-*s  %-*s  %s\n", w[1], rows[r, 1], w[2], rows[r, 2], w[3], rows[r, 3], w[4], rows[r, 4], w[5], rows[r, 5], w[6], rows[r, 6], rows[r, 7]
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

recheck_match() {
    [ "$wt_path" = "$target_path" ] || return 0
    recheck_seen=1
    is_main=0
    [ "$wt_index" -eq 1 ] && is_main=1
    branch_label=${wt_branch:-"(detached)"}
    [ "$wt_bare" -eq 0 ] || branch_label="(bare)"
    merged=no
    [ "$wt_bare" -eq 1 ] || merged=$(check_merged "$wt_branch" "$wt_head")
    dirty=$(check_dirty "$wt_path" "$wt_bare" "$wt_prunable")
    agent=$(check_agent "$wt_path")
    if is_candidate "$is_main" "$wt_bare" "$wt_locked" "$wt_prunable" "$merged" "$dirty" "$agent" "$branch_label" && [ "$branch_label" = "$target_branch" ]; then
        recheck_ok=1
    fi
}

rc=0
while IFS='	' read -r c_branch c_path; do
    if ! load_pane_cwds; then
        rc=1
        break
    fi
    target_path=$c_path
    target_branch=$c_branch
    recheck_seen=0
    recheck_ok=0
    git -c core.quotePath=false worktree list --porcelain > "$tmp/recheck"
    parse_porcelain "$tmp/recheck" recheck_match
    if [ "$recheck_seen" -eq 0 ] || [ "$recheck_ok" -eq 0 ]; then
        printf 'Saltando %s: ya no cumple las condiciones de borrado.\n' "$c_path" >&2
        continue
    fi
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
