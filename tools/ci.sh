#!/bin/sh
# tools/ci.sh: gate before every PR; CI_BASELINE=1 lowers (never raises) tools/ci-baseline.txt; J=<jobs>.
set -u
cd "$(dirname "$0")/.."
[ -d /opt/homebrew/opt/rustup/bin ] && PATH=/opt/homebrew/opt/rustup/bin:$PATH
export PATH
J=${J:-2}
BASE=tools/ci-baseline.txt
O=target/ci
mkdir -p $O
T0=$(date +%s)
fail=0
summary=""
failed=""
failed_step=""
write_result() {
    status=$?
    trap - EXIT
    sha=$(git rev-parse HEAD 2>/dev/null)
    dirty=false
    [ -z "$(git status --porcelain --untracked-files=normal 2>/dev/null)" ] || dirty=true
    ts=$(date +%s)
    ok=false
    [ "$status" -eq 0 ] && ok=true
    failed_json=null
    [ -z "$failed_step" ] || failed_json="\"$failed_step\""
    tmp="$O/result.json.tmp.$$"
    if [ -n "$sha" ] && printf '{"sha":"%s","dirty":%s,"ok":%s,"failed":%s,"ts":%s}\n' "$sha" "$dirty" "$ok" "$failed_json" "$ts" > "$tmp"; then
        mv -f "$tmp" "$O/result.json"
    else
        rm -f "$tmp"
    fi
    exit "$status"
}
trap write_result EXIT
step() { summary="$summary$(printf '%-8s %-6s %4ss  %s' "$1" "$2" "$3" "$4")
"; [ "$2" = ok ] || { fail=1; failed="$failed $1"; [ -n "$failed_step" ] || failed_step="$1"; }; }

[ -f Cargo.toml ] || { echo "ci: no Cargo.toml yet (B-2)"; exit 2; }

ratchet() {
    [ -f $BASE ] || touch $BASE
    awk -v kind="$1" -v upd="${CI_BASELINE:-}" -v base="$BASE" '
        FILENAME == base { if ($1 == kind) b[$2] = $3; next }
        { c[$2] = $3 }
        END {
            for (k in b) if (!(k in c)) c[k] = 0
            for (k in c) {
                n = (k in b) ? b[k] : 0
                if (c[k] > n) { printf "  sube %s %s: %d -> %d\n", kind, k, n, c[k]; bad = 1 }
                else if (c[k] < n && upd == "") { printf "  baja %s %s: %d -> %d (CI_BASELINE=1 tools/ci.sh baja la base)\n", kind, k, n, c[k]; bad = 1 }
            }
            exit bad
        }' $BASE "$2"
    r=$?
    if [ -n "${CI_BASELINE:-}" ]; then
        { grep -v "^$1 " $BASE; awk -v kind="$1" -v base="$BASE" '
            FILENAME == base { if ($1 == kind) b[$2] = $3; next }
            { n = ($2 in b) ? ($3 < b[$2] ? $3 : b[$2]) : $3; if (n > 0) print kind, $2, n }' $BASE "$2"; } | sort > $O/base.new
        mv $O/base.new $BASE
    fi
    return $r
}

t=$(date +%s)
if cargo fmt --all --check > $O/fmt.log 2>&1; then step fmt ok $(( $(date +%s) - t )) ""
else step fmt FALLA $(( $(date +%s) - t )) "cargo fmt --all"; head -20 $O/fmt.log; fi

t=$(date +%s)
if cargo clippy --workspace --all-targets -j$J --message-format=json -q > $O/clippy.json 2> $O/clippy.err; then
    python3 -c '
import json, sys
seen = set()
for l in open(sys.argv[1]):
    m = json.loads(l)
    d = m.get("message") if m.get("reason") == "compiler-message" else None
    if not d or d["level"] != "warning" or not d.get("code"):
        continue
    sp = next((s for s in d["spans"] if s["is_primary"]), {"file_name": "-", "line_start": 0, "column_start": 0})
    seen.add((d["code"]["code"], sp["file_name"], sp["line_start"], sp["column_start"]))
for k in sorted(seen):
    print("%s %s:%d:%d" % k)
' $O/clippy.json > $O/clippy.txt
    awk '{ n[$1]++ } END { for (k in n) print "clippy", k, n[k] }' $O/clippy.txt > $O/clippy.count
    total=$(wc -l < $O/clippy.txt | tr -d ' ')
    if ratchet clippy $O/clippy.count > $O/clippy.diff; then step clippy ok $(( $(date +%s) - t )) "$total avisos"
    else step clippy FALLA $(( $(date +%s) - t )) "$total avisos, distinto de la base"; cat $O/clippy.diff; fi
else
    step clippy FALLA $(( $(date +%s) - t )) "no compila"; tail -20 $O/clippy.err
fi

t=$(date +%s)
if cargo test --workspace -j$J -q > $O/test.log 2>&1; then step test ok $(( $(date +%s) - t )) "$(grep -E '^test result' $O/test.log | awk '{p+=$4} END {print p+0 " pasan"}')"
else step test FALLA $(( $(date +%s) - t )) ""; grep -E '^(---- |test .* FAILED|error)' $O/test.log | head -20; fi

t=$(date +%s)
if tools/deps-check > $O/deps-check.log 2>&1; then step deps ok $(( $(date +%s) - t )) ""
else step deps FALLA $(( $(date +%s) - t )) "reglas de dependencias"; cat $O/deps-check.log; fi

t=$(date +%s)
if python3 tools/guards/colors.py > $O/colors.log 2>&1; then step colors ok $(( $(date +%s) - t )) ""
else step colors FALLA $(( $(date +%s) - t )) "colores literales"; cat $O/colors.log; fi

t=$(date +%s)
if python3 tools/guards/platform.py > $O/platform.log 2>&1; then step platform ok $(( $(date +%s) - t )) ""
else step platform FALLA $(( $(date +%s) - t )) "código de SO"; cat $O/platform.log; fi

t=$(date +%s)
if sh tools/guards/tests/run.sh > $O/guards-test.log 2>&1; then step guards-test ok $(( $(date +%s) - t )) ""
else step guards-test FALLA $(( $(date +%s) - t )) "casos de guardas"; cat $O/guards-test.log; fi

printf '\n%s' "$summary"
echo "ci: $(if [ $fail = 0 ]; then echo ok; else echo "FAIL$failed"; fi) en $(( $(date +%s) - T0 )) s ($(git rev-parse --short HEAD 2>/dev/null)$(git diff --quiet HEAD 2>/dev/null || echo ' + sin commitear'))"
exit $fail
