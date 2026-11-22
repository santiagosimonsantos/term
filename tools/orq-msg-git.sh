#!/bin/sh
# Buzón entre puestos por la rama orq-bus de origin: orq-msg-git.sh send <para> <de> <texto…> | recv <yo> | peek <yo> | watch <yo>
D=${ORQ_BUS_GIT:-$HOME/.orq-bus-git-agent-terminal}
R=${ORQ_BUS_REMOTE:-$(git -C "$(dirname "$0")/.." remote get-url origin)}
S=$(dirname "$0")/orq-msg.sh
g() { git -C "$D" "$@"; }
if [ ! -d "$D/.git" ]; then
  git clone -q --branch orq-bus --single-branch "$R" "$D" 2>/dev/null || { git init -q -b orq-bus "$D" && g remote add origin "$R"; }
fi
[ "$(g remote get-url origin)" = "$R" ] || { echo "$D apunta a otro remoto: usa ORQ_BUS_GIT" >&2; exit 1; }
[ -e "$D/.gitignore" ] || printf '.vistos\n*.tmp\n' > "$D/.gitignore"
sync() { g pull -q --no-rebase --no-edit origin orq-bus 2>/dev/null; }
push() {
  g add -A && g commit -q -m "$1" || return 0
  for i in 1 2 3 4 5; do g push -q origin orq-bus 2>/dev/null && return 0; sync; done
  echo "no se pudo subir al buzón" >&2; return 1
}
export ORQ_BUS=$D
case "$1" in
  send) sync; sh "$S" "$@" && push "msg $2 <- $3" ;;
  recv) sync; sh "$S" "$@"; push "leidos $2" ;;
  peek) sync; sh "$S" "$@" ;;
  watch)
    mkdir -p "$D/$2"; touch "$D/$2/.vistos"
    while true; do
      sync
      for f in "$D/$2"/*.md; do
        [ -e "$f" ] || break
        n=$(basename "$f"); grep -qx "$n" "$D/$2/.vistos" && continue
        echo "mensaje nuevo para $2: $n (léelo con: tools/orq-msg-git.sh recv $2)"; echo "$n" >> "$D/$2/.vistos"
      done
      sleep 20
    done ;;
  *) echo "uso: $0 send <para> <de> <texto> | recv <yo> | peek <yo> | watch <yo>" >&2; exit 2 ;;
esac
