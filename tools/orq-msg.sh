#!/bin/sh
# Buzón entre orquestadores del mismo puesto: orq-msg.sh send <para> <de> <texto…> | recv <yo> | peek <yo> | watch <yo>
B=${ORQ_BUS:-$HOME/.orq-bus-agent-terminal}
case "$1" in
  send)
    to=$2 from=$3; shift 3
    mkdir -p "$B/$to"
    f="$B/$to/$(date +%Y%m%d-%H%M%S)-$from-$$.md"
    printf 'De: %s\nFecha: %s\n\n%s\n' "$from" "$(date '+%Y-%m-%d %H:%M:%S')" "$*" > "$f.tmp" && mv "$f.tmp" "$f" && echo "enviado: $f" ;;
  recv)
    mkdir -p "$B/$2/leidos"
    for f in "$B/$2"/*.md; do
      [ -e "$f" ] || exit 0
      echo "== $(basename "$f")"; cat "$f"; echo
      mv "$f" "$B/$2/leidos/"
    done ;;
  peek)
    ls "$B/$2"/*.md 2>/dev/null | wc -l | tr -d ' ' ;;
  watch)
    mkdir -p "$B/$2"; touch "$B/$2/.vistos"
    while true; do
      for f in "$B/$2"/*.md; do
        [ -e "$f" ] || break
        n=$(basename "$f"); grep -qx "$n" "$B/$2/.vistos" && continue
        echo "mensaje nuevo para $2: $n (léelo con: tools/orq-msg.sh recv $2)"; echo "$n" >> "$B/$2/.vistos"
      done
      sleep 5
    done ;;
  *) echo "uso: $0 send <para> <de> <texto> | recv <yo> | peek <yo> | watch <yo>" >&2; exit 2 ;;
esac
