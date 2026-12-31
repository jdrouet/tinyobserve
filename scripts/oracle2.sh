#!/usr/bin/env bash
# Runs a storage benchmark or a load scenario on oracle2 and publishes the result file (#614, ADR 0049).
# oracle2 is the only host. A remote supervisor holds the lock and cleans oracle2 before it releases it.
# The remote and jq programs are single-quoted on purpose.
# shellcheck disable=SC2016
set -euo pipefail
unset CDPATH
orig=$PWD
cd -P -- "$(dirname -- "$0")/.."
repo=$PWD

HOST=oracle2
LOCK=/run/lock/tinyobserve-oracle2.lock
MAX_LOAD=0.5
DATASET_START=1796860800
# The one UTC day of the generated dataset.
DAY=$(date -u -d "@$DATASET_START" +%F)
TUNNEL_INGEST=24318
TUNNEL_API=28080
REMOTE_INGEST=34318
REMOTE_API=38080
RUN_RE='^/[A-Za-z0-9._/-]+/tinyobserve-run\.[A-Za-z0-9]{6}$'
DROP='sudo -n sh -c "sync && echo 3 > /proc/sys/vm/drop_caches"'
KNOBS='"RAMP_START","RAMP_STEP","STEP_SECONDS","MAX_STEPS","LATENCY_TARGET_MS","DURATION_SECONDS","INGEST_PER_MINUTE"'
SSH=(ssh -T -o BatchMode=yes -o ControlPath=none -o ConnectTimeout=15
  -o ServerAliveInterval=15 -o ServerAliveCountMax=4)

# Runs with the lock and the preflight; owns the run directory and cleans it before the lock is released.
SUPERVISOR=$(
  cat <<'EOF'
sha=$1 mode=$2
L=/run/lock/tinyobserve-oracle2.lock
RUN= ended= bad= alive= finished= paused= pending=
PP="^(sudo -n )?(timeout [0-9]+ )?perf (record|script) "
now() { date -u +%Y-%m-%dT%H:%M:%SZ; }
note() { echo "$(now) $sha $1" >"$L"; }
refuse() { echo "refused $1"; note refused; exit 3; }
owned() {
  c=$(readlink "/proc/$1/cwd" 2>/dev/null) && { [ "$c" = "$RUN" ]; return; }
  [ -e "/proc/$1" ] || return 1
  grep -q ") Z" "/proc/$1/stat" 2>/dev/null && return 1
  return 2
}
scan() {
  alive=
  extra=$(pgrep -f "^\./tinyobserve"); s=$?
  [ "$s" -le 1 ] || bad=1
  pidlist=$(cat "$RUN/pids") || bad=1
  for p in $pidlist $extra; do
    owned "$p"
    case $? in 0) alive="$alive $p" ;; 2) bad=1 ;; esac
  done
}
unpause() {
  [ -n "$paused" ] || return 0
  if sudo -n docker unpause "$paused" </dev/null >/dev/null 2>&1 || [ "$(sudo -n docker inspect -f "{{.State.Status}}" "$paused" </dev/null 2>/dev/null)" = running ]; then paused=; else bad=1; echo "boinc could not be resumed"; fi
}
end() {
  rc=$?
  [ -z "$ended" ] || exit "$rc"
  ended=1
  trap "" TERM INT
  [ -n "$RUN" ] || {
    unpause
    if [ -n "$bad" ]; then note "NOT clean"; echo "NOT clean"; exit 1; fi
    [ "$rc" -eq 3 ] || { note aborted; echo aborted; }
    exit "$rc"
  }
  flock "$RUN/admit" rm -f "$RUN/open" || bad=1
  scan
  for p in $alive; do owned "$p" && kill -TERM "$p" 2>/dev/null; done
  i=0
  while [ "$i" -lt 30 ]; do scan; [ -n "$alive" ] || break; sleep 1; i=$((i + 1)); done
  if [ -n "$alive" ]; then
    for p in $alive; do owned "$p" && kill -KILL "$p" 2>/dev/null; done
    i=0
    while [ "$i" -lt 10 ]; do sleep 1; scan; [ -n "$alive" ] || break; i=$((i + 1)); done
    [ -z "$alive" ] || { bad=1; echo "processes still running:$alive"; }
  fi
  i=0
  while [ "$i" -lt 930 ] && pgrep -f "$PP" >/dev/null; do sleep 1; i=$((i + 1)); done
  rm -rf "$RUN" || bad=1
  procs=$(pgrep -af "^[^ ]*tinyobserve"); s=$?
  case $s in
    0) bad=1; echo "tinyobserve processes remain:"; echo "$procs" ;;
    1) ;;
    *) bad=1; echo "process probe failed" ;;
  esac
  procs=$(pgrep -af "$PP"); s=$?
  case $s in
    0) bad=1; echo "perf processes remain:"; echo "$procs" ;;
    1) ;;
    *) bad=1; echo "process probe failed" ;;
  esac
  set -- "$HOME"/tinyobserve-run.*
  if [ -e "$1" ]; then bad=1; echo "run directories remain: $*"; fi
  unpause
  if [ -n "$bad" ]; then v="NOT clean"; elif [ -n "$finished" ] && [ "$rc" -eq 0 ]; then v=clean; else v=aborted; fi
  note "$v"
  echo "$v"
  [ "$v" != "NOT clean" ] || exit 1
  exit "$rc"
}
trap "" HUP PIPE
exec 9>>"$L" || exit 1
flock -n -E 75 9; s=$?
if [ "$s" -eq 75 ]; then echo busy; cat "$L"; exit 75; fi
[ "$s" -eq 0 ] || { echo "flock failed with status $s"; exit 1; }
note running
# Only a container this run paused, by full ID, is resumed. The pause client runs in its own session so a group signal cannot kill it.
# A TERM or INT during the pause is honoured right after it.
trap end EXIT
trap "pending=143" TERM
trap "pending=130" INT
b=$(sudo -n docker ps -a --no-trunc --filter "name=^/?boinc\$" --format "{{.ID}} {{.State}}" </dev/null) || refuse "boinc state probe failed"
cid=${b% *} st=${b#* }
case $st in
  running) setsid -w sudo -n docker pause "$cid" </dev/null >/dev/null 2>&1 && paused=$cid || refuse "boinc could not be paused"; st=paused ;;
  paused) st=already-paused ;;
  "") st=absent ;;
esac
trap "exit 143" TERM
trap "exit 130" INT
[ -z "$pending" ] || exit "$pending"
echo "pf boinc=$st"
read -r l1 l5 l15 rest </proc/loadavg
echo "pf loadavg=$l1 $l5 $l15"
svc=$(systemctl is-active tinyobserve 2>/dev/null </dev/null)
echo "pf service=$svc"
echo "pf otelcol_contrib=$(systemctl is-active otelcol-contrib 2>/dev/null </dev/null)"
echo "pf crowdsec=$(systemctl is-active crowdsec 2>/dev/null </dev/null)"
procs=$(pgrep -af "^[^ ]*tinyobserve"); pst=$?
count=0
[ -z "$procs" ] || count=$(printf "%s\n" "$procs" | wc -l)
echo "pf processes=$count"
[ -z "$procs" ] || printf "%s\n" "$procs" | sed "s/^/pf process=/"
cpu=$(grep -m1 "^model name" /proc/cpuinfo)
echo "pf cpu=${cpu#*: }"
echo "pf nproc=$(nproc)"
read -r k mem u </proc/meminfo
echo "pf mem_total_kib=$mem"
echo "pf kernel=$(uname -r)"
why=
case $svc in
  inactive | failed) ;;
  "") why="service state probe failed" ;;
  *) why="tinyobserve service is $svc" ;;
esac
[ "$pst" -le 1 ] || why="process probe failed"
[ "$count" -eq 0 ] || why="$count tinyobserve processes are running"
[ -z "$why" ] || refuse "$why"
if [ "$mode" = cold ]; then
  sudo -n sh -c "sync && echo 3 > /proc/sys/vm/drop_caches" </dev/null || refuse "cache drop refused"
  echo "pf drop=ok"
fi
rm -rf "$HOME"/tinyobserve-run.* || refuse "stale run directories cannot be removed"
RUN=$(mktemp -d "$HOME/tinyobserve-run.XXXXXX") || exit 1
RUN=$(cd "$RUN" && pwd -P)
touch "$RUN/open" "$RUN/admit" "$RUN/pids" || exit 1
echo "held $RUN"
line=
read -r line && [ "$line" = finish ] && finished=1
exit 0
EOF
)

# Runs one work command in the run directory, only while the run is open, and registers its pid.
WRAP='cd "$1" || exit 1; shift; exec 8>admit; flock 8 || exit 1; [ -e open ] || { echo "run closed" >&2; exit 1; }; echo $$ >>pids || exit 1; flock -u 8; exec 8>&-; exec "$@"'

STOP='p=$(cat server.pid); d=$(pwd -P); mine() { [ "$(readlink "/proc/$p/cwd" 2>/dev/null)" = "$d" ]; }; mine && kill -TERM "$p" 2>/dev/null; i=0; while mine && [ "$i" -lt 30 ]; do sleep 1; i=$((i + 1)); done; if mine; then echo "tinyobserve ignored TERM, killing it" >&2; kill -KILL "$p"; sleep 1; fi; ! mine'

TIME='/usr/bin/time -o rusage -f "%e %U %S %M"'

# Runs a command in the run directory and records the CPU counters around it and the size of a directory each second.
# The sampler also ends with the run, in case a teardown misses its pid.
MEASURE='d=$1; shift; du -sb "$d" >disk || exit 1; while sleep 1 && [ -e open ]; do du -sb "$d"; done >>disk 2>/dev/null & l=$!; head -n 1 /proc/stat >cpu; "$@" & p=$!; echo "$l $p" >>pids; wait "$p"; s=$?; head -n 1 /proc/stat >>cpu; kill "$l" 2>/dev/null; exit "$s"'

PERF='sudo -n perf record -e cpu-clock -F 99 --call-graph dwarf --no-buildid-cache -q'

# Folds perf script text (comm line, tab-indented "ip sym" frames leaf first, blank line) into "comm;root;...;leaf count" lines.
FOLD='function emit() { if (have) { s = comm; for (i = n; i >= 1; i--) s = s ";" fr[i]; cnt[s]++ } have = 0; n = 0 }
/^[ \t]*$/ { emit(); next }
/^\t/ { f = $0; if (!sub(/^[ \t]*[^ \t]+[ \t]+/, "", f)) f = "[unknown]"; gsub(/;/, ":", f); fr[++n] = f; next }
{ emit(); comm = $0; gsub(/^[ \t]+|[ \t]+$/, "", comm); gsub(/;/, ":", comm); have = 1 }
END { emit(); for (s in cnt) print s, cnt[s] }'

# Reads folded lines and prints "self% total%  name" for each function at or above 0.5%; a frame counts once per stack for total.
SHARES='{ i = match($0, / [0-9]+$/); c = substr($0, i + 1) + 0; m = split(substr($0, 1, i - 1), fr, ";"); sum += c
  self[fr[m]] += c; delete seen
  for (j = 1; j <= m; j++) if (!(fr[j] in seen)) { seen[fr[j]] = 1; tot[fr[j]] += c } }
END { for (k in tot) if (tot[k] * 200 >= sum || self[k] * 200 >= sum) printf "%5.1f%% %5.1f%% %s\n", self[k] * 100 / sum, tot[k] * 100 / sum, k }'

PROC='set -e; p=$(cat server.pid); s=$(cat "/proc/$p/stat"); set -- ${s##*) }; echo "ticks=$((${12} + ${13}))"; echo "clk=$(getconf CLK_TCK)"; echo "hwm=$(sed -n "s/^VmHWM:[[:space:]]*\([0-9]*\) kB.*/\1/p" "/proc/$p/status")"'

STATE='read -r l r </proc/loadavg; echo "load=$l"; echo "service=$(systemctl is-active tinyobserve)"; p=$(pgrep -af "^[^ ]*tinyobserve"); echo "pgrep=$?"; echo "processes=$(printf "%s" "$p" | grep -c .)"'

DEV_DOCKERFILE='# check=skip=InvalidDefaultArgInFrom
ARG RUST_IMAGE
FROM ${RUST_IMAGE} AS build
ARG PACKAGES
RUN apk add --no-cache musl-dev
WORKDIR /src
COPY . .
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/src/target,sharing=locked \
    find crates -type f -exec touch {} + \
 && mkdir /out \
 && for p in $PACKAGES; do cargo build --release --locked -p "$p" && cp "target/release/$p" /out/ || exit 1; done
FROM scratch
COPY --from=build /out/ /'

JQ_LIB='
def stats($fl):
  if any(.[]; . == null) then {median: null, min: null, max: null}
  else sort as $s | ($s | length) as $n
    | {median: (if $n % 2 == 1 then $s[$n / 2 | floor]
                else $s[$n / 2 - 1] as $lo | $s[$n / 2] as $hi
                  | $lo + (($hi - $lo) / 2 | if $fl then floor else . end) end),
       min: $s[0], max: $s[-1]}
  end;
def lat($s; $e; $q): $s | map(.endpoints[$e].latency_ms[$q]) | stats(false);
def summarize:
  map(.summary) as $s
  | {endpoints: ($s[0].endpoints | keys_unsorted | map(select(. != "load"))
      | map(. as $e | {key: $e, value: {p50: lat($s; $e; "p50"), p95: lat($s; $e; "p95"), p99: lat($s; $e; "p99"),
          throughput_per_second: ($s | map(.endpoints[$e].throughput_per_second) | stats(false))}})
      | from_entries),
     highest_sustained_rate: (if $s[0].ingest then ($s | map(.ingest.highest_sustained_rate) | stats(false)) else null end),
     dropped_iterations: ($s | map(.dropped_iterations) | stats(false))};
def bench_usage:
  {max_rss_kib: (map(.rusage.max_rss_kib) | stats(false)),
   cpu_percent: (map(.rusage | if .wall_s > 0 then (.user_s + .sys_s) * 100 / .wall_s else null end) | stats(false))};
def load_usage:
  {server_cpu_percent: (if .[0].summary.scenario == "ingest"
     then (map(.server.cpu_s * 100 / .summary.duration_seconds) | stats(false)) else null end),
   server_max_rss_kib: (map(.server.max_rss_kib) | stats(false)),
   k6_cpu_percent: (map(.k6.cpu_percent) | stats(false)),
   k6_host_cpu_percent: (map(.k6_host.cpu_percent) | stats(false))};
'
COMMON='{kind: $kind, size: $size, mode: $mode, commit: $commit, runner_commit: $runner, invocation: $inv,
  host: $pre[0].host, preflight: ($pre[0].preflight + {max_load: $max} + $start[0]), started_at: $t0, finished_at: $t1,
  steal_percent: $steal}'
BENCH_RESULT='. as $runs | ($runs | map(.samples) | add) as $all | ($all | stats(true)) as $s
  | '"$COMMON"' + {store: $store, engine: $engine, scenario: $scenario, seed: 1, dataset_start: $dstart,
      setup_command: (if $setup == "" then null else $setup end), runs: $runs, unit: "ns"}
  + $s + {samples: $all, items: $runs[0].items,
      items_per_second: (if $scenario == "ingest" and $s.median != null then $runs[0].items * 1e9 / $s.median else null end)}
  + ($runs | bench_usage)'
LOAD_RESULT='. as $runs | '"$COMMON"' + {scenario: $scenario, dataset_start: $dstart, env: $env[0], runs: $runs}
  + summarize + ($runs | load_usage) + {http_probe_ms: $probe[0], network: "k6 ran on the workstation through an SSH tunnel to oracle2; every latency includes the tunnel"}'

profile='' profiled=0 release_wait=120 work='' lock_pid='' child='' k6_pid='' staged='' verdict=none held='' refused='' tunnel_open='' released='' lock_status=0 run='' flag='' merging=''

x() { "$@" 7>&-; }
log() { echo "oracle2: $*" >&2; }
die() {
  echo "$1" >&2
  exit "${2:-1}"
}
usage() {
  echo "usage: scripts/oracle2.sh bench STORE SCENARIO --mode cold|warm [--commit REV] [--size small|6h|day] [--engine sqlite|parquet|parquet-merged|parquet-compacted] [--runs N] [--out FILE] [--profile]" >&2
  echo "       scripts/oracle2.sh load SCENARIO --mode cold|warm [--commit REV] [--size small|day] [--engine sqlite|parquet] [--runs N] [--out FILE]" >&2
  echo "       scripts/oracle2.sh check" >&2
  echo "bench STORE convert times tinyobserve convert on a SQLite day ingested on the workstation; it takes no other engine and no --profile." >&2
  echo "--profile writes FILE.folded and FILE.txt (--out is the stem) and no result file." >&2
  echo "A run first removes the work directory and SSH tunnel of an earlier run whose process is gone. A reused pid keeps them until that process ends; a run killed before it wrote its pid leaves a directory that is skipped; a directory under another TMPDIR is not seen." >&2
  exit 2
}

# Removes the leftovers of runs killed with SIGKILL: only a directory whose owner pid is not running (#633, ADR 0049).
# Never fails the run; a directory whose tunnel cannot be closed is kept for the next run.
sweep() {
  local d p err
  for d in "${TMPDIR:-/var/tmp}"/tinyobserve-run.*; do
    [ -f "$d/pid" ] || continue
    IFS= read -r p <"$d/pid" || continue
    [[ $p =~ ^[0-9]+$ ]] || continue
    ! kill -0 "$p" 2>/dev/null || continue
    if [ -e "$d/tunnel.sock" ]; then
      if err=$(ssh -S "$d/tunnel.sock" -o LogLevel=ERROR -O check "$HOST" </dev/null 2>&1 >/dev/null); then
        if ! ssh -S "$d/tunnel.sock" -O exit "$HOST" </dev/null >/dev/null 2>&1; then
          log "the tunnel of a killed run (pid $p) could not be closed, kept: $d"
          continue
        fi
      elif [[ $err != *"connect($d/tunnel.sock): Connection refused"* && $err != *"connect($d/tunnel.sock): No such file or directory"* ]]; then
        log "could not check the tunnel of a killed run (pid $p), kept: $d"
        continue
      fi
    fi
    if rm -rf -- "$d"; then
      log "removed the work directory and tunnel of a killed run (pid $p): $d"
    else
      log "could not remove the work directory of a killed run (pid $p): $d"
    fi
  done
}

# Accepts a k6 run only when it exited 0 and left a summary that passed.
k6_accepted() { [ "$1" -eq 0 ] && [ -f "$2" ] && x jq -se 'length == 1 and .[0].passed == true' "$2" >/dev/null 2>&1; }
# Accepts one JSON line that holds the commit and exactly N numeric samples.
bench_line_ok() {
  [ "$(x wc -l <"$1")" -eq 1 ] &&
    x jq -se --arg c "$2" --argjson n "$3" 'length == 1 and (.[0] | type == "object" and .commit == $c and (.samples | type == "array" and length == $n and all(.[]; type == "number" and (isnan | not) and (isinfinite | not))))' "$1" >/dev/null 2>&1
}
load_line() { x jq -c --arg c "$1" --argjson s "${3:-null}" --argjson h "${4:-null}" --argjson k "${5:-null}" '{command: $c, summary: ., server: $s, k6: $k, k6_host: $h}' "$2"; }
# Parses the last line of a GNU time -f "%e %U %S %M" file.
rusage_json() { x tail -n 1 "$1" | x jq -Rec 'split(" ") | map(tonumber + 0)
  | if length == 4 and all(.[]; . >= 0 and (isnan | not) and (isinfinite | not))
    then {wall_s: .[0], user_s: .[1], sys_s: .[2], max_rss_kib: .[3]} else error("not a resource use line") end'; }
# Turns find -printf "%s %P\n" lines into [{path, bytes}], sorted by path.
files_json() { x jq -Rsc 'split("\n") | map(select(length > 0) | capture("^(?<b>[0-9]+) (?<p>.+)$") | {path: .p, bytes: (.b | tonumber)}) | sort_by(.path)' "$1"; }
# Takes two PROC samples of the server (one key=value per line) and returns its CPU seconds and peak RSS.
server_usage() {
  x jq -nc --rawfile a "$1" --rawfile b "$2" '
    def kv: split("\n") | map(select(contains("=")) | split("=") | {(.[0]): (.[1] | tonumber)}) | add;
    ($a | kv) as $a | ($b | kv) as $b | {cpu_s: (($b.ticks - $a.ticks) / $b.clk), max_rss_kib: ($b.hwm + 0)}'
}
# Takes two first lines of /proc/stat and the CPU count: the busy share of all CPUs in percent, iowait counted as idle.
host_cpu() {
  x jq -nc --rawfile a "$1" --rawfile b "$2" --argjson n "$3" '
    def cpu: rtrimstr("\n") | split(" ") | map(select(. != "")) | .[1:9] | map(tonumber);
    ($a | cpu) as $a | ($b | cpu) as $b
    | (($b | add) - ($a | add)) as $total | ((($b[3] + $b[4]) - ($a[3] + $a[4]))) as $idle
    | {nproc: $n, cpu_percent: (100 * ($total - $idle) / $total)}'
}
# Takes two first lines of /proc/stat: the share of CPU time the hypervisor took between them, in percent to 2 decimals.
# guest and guest_nice are left out because user and nice already count them; null when no CPU time passed.
steal_percent() {
  x jq -n --arg a "$1" --arg b "$2" '
    def cpu: split(" ") | map(select(. != "")) | if .[0] != "cpu" or length < 9 then error("not a cpu line") else .[1:9] | map(tonumber) end;
    ($a | cpu) as $a | ($b | cpu) as $b
    | (($b | add) - ($a | add)) as $total
    | if $total <= 0 then null else 10000 * ($b[7] - $a[7]) / $total | round / 100 end'
}

# Takes the k6 container's cpu.stat, the wall seconds of its window and the CPU count: its CPU seconds and share of all CPUs, 0 to 100.
k6_cpu() {
  x jq -nc --rawfile s "$1" --argjson w "$2" --argjson n "$3" '
    (($s | capture("(^|\n)usage_usec (?<u>[0-9]+)(\n|$)") // error("no usage_usec")).u | tonumber / 1000000) as $c
    | {cpu_s: $c, cpu_percent: ($c * 100 / ($w * $n))}'
}

# Prints "self% total% name" rows from folded stacks, largest total first.
shares() { x awk "$SHARES" "$1" | x env LC_ALL=C sort -k2,2nr -k3; }

# Takes the ingest token, the API token, the data directory, the engine and the config.rs of the commit.
load_config() {
  printf '[ingest]\nlisten = "127.0.0.1:%s"\ntokens = ["%s"]\n\n[api]\nlisten = "127.0.0.1:%s"\ntokens = ["%s"]\n\n[storage]\ndata_dir = "%s"\n' \
    "$REMOTE_INGEST" "$1" "$REMOTE_API" "$2" "$3"
  # SQLite is the default and the key is left out, so that older commits can be measured.
  [ "$4" = sqlite ] && return 0
  printf 'metrics = "%s"\n' "$4"
  # A commit without the logs or the traces key refuses it.
  ! grep -qE '^ *pub logs: ' "$5" || printf 'logs = "%s"\n' "$4"
  ! grep -qE '^ *pub traces: ' "$5" || printf 'traces = "%s"\n' "$4"
}

# Takes the commit, the name, the engine, the size and the mode: the default result path without its extension.
result_stem() {
  local name=$2
  [ "$3" = sqlite ] || name=$name-$3
  echo "docs/experiments/results/$1/$name-$4-$5"
}

# Links the result into place without replacing anything; the staged copy is removed by the exit trap.
publish() {
  mkdir -p -- "$(dirname -- "$2")" || return 1
  staged=$(mktemp "$2.XXXXXX") || return 1
  cp -- "$1" "$staged" || return 1
  ln -T -- "$staged" "$2" || return 1
  if rm -f -- "$staged"; then staged=; fi
}

run_check() {
  local fail=0 k a mocks root=0
  [ "$(id -u)" -ne 0 ] || root=1
  mocks="$(type -t sleep) $(type -t ssh) $(type -t rm)"
  t=$(mktemp -d)
  trap 'rm -rf "$t"' EXIT
  expect() { [ "$2" = "$3" ] || { echo "check failed: $1: got $2, want $3" >&2; fail=1; }; }
  st() { printf '%s' "$1" | jq -c "${JQ_LIB}stats($2) | [.median, .min, .max] | map(if type == \"number\" then . + 0 else . end)"; }
  expect "floor, even" "$(st '[5,1,4,2]' true)" '[3,1,5]'
  expect "floor, odd" "$(st '[3,1,2]' true)" '[2,1,3]'
  expect "floor, half gap" "$(st '[7,8]' true)" '[7,7,8]'
  expect "no floor, half gap" "$(st '[7,8]' false)" '[7.5,7,8]'
  expect "no floor, float" "$(st '[1.5,2.0]' false)" '[1.75,1.5,2]'
  expect "null with floor" "$(st '[1,null]' true)" '[null,null,null]'
  expect "null without floor" "$(st '[1,null]' false)" '[null,null,null]'
  fixture() {
    jq -nc --argjson p "$1" --argjson r "$2" '{scenario: "query", passed: true, start: 1796860800,
      files: {logs: 1, metrics: 1, traces: 1}, duration_seconds: 10,
      totals: {requests: 4, ok: 4, refused: 0, timeouts: 0, errors: 0},
      endpoints: {
        load: {requests: 9, ok: 9, refused: 0, timeouts: 0, errors: 0, throughput_per_second: null, latency_ms: null},
        "metrics.rate": {requests: 2, ok: 2, refused: 0, timeouts: 0, errors: 0, throughput_per_second: $r,
          latency_ms: {p50: ($p - 4), p95: $p, p99: ($p + 1), max: ($p + 2)}},
        "traces.lookup": {requests: 2, ok: 0, refused: 0, timeouts: 0, errors: 2, throughput_per_second: 0, latency_ms: null}},
      ingest: null}'
  }
  fixture 7 1.5 >"$t/q1.json"
  fixture 8 2.5 >"$t/q2.json"
  { load_line "c" "$t/q1.json"; load_line "c" "$t/q2.json"; } >"$t/q.jsonl"
  k=$(jq -s "${JQ_LIB}summarize" "$t/q.jsonl")
  expect "load excluded" "$(jq -c '.endpoints | keys' <<<"$k")" '["metrics.rate","traces.lookup"]'
  expect "p95 median" "$(jq -c '.endpoints["metrics.rate"].p95.median' <<<"$k")" '7.5'
  expect "p50 median" "$(jq -c '.endpoints["metrics.rate"].p50.median' <<<"$k")" '3.5'
  expect "throughput median" "$(jq -c '.endpoints["metrics.rate"].throughput_per_second.median' <<<"$k")" '2'
  expect "null latency" "$(jq -c '.endpoints["traces.lookup"].p95' <<<"$k")" '{"median":null,"min":null,"max":null}'
  expect "no ingest rate for query" "$(jq -c '.highest_sustained_rate' <<<"$k")" 'null'
  for a in 4 null; do
    jq -c --argjson h "$a" '.scenario = "ingest" | .ingest = {highest_sustained_rate: $h}' "$t/q1.json" >"$t/i$a.json"
  done
  { load_line "c" "$t/i4.json"; load_line "c" "$t/inull.json"; } >"$t/i.jsonl"
  expect "null sustained rate" "$(jq -sc "${JQ_LIB}summarize | .highest_sustained_rate" "$t/i.jsonl")" '{"median":null,"min":null,"max":null}'
  expect "k6 passed summary" "$(k6_accepted 0 "$t/q1.json" && echo yes || echo no)" yes
  expect "k6 non-zero exit with passed summary" "$(k6_accepted 99 "$t/q1.json" && echo yes || echo no)" no
  expect "k6 missing summary" "$(k6_accepted 0 "$t/none.json" && echo yes || echo no)" no
  jq -c '.passed = false' "$t/q1.json" >"$t/failed.json"
  { jq -c '.passed = false' "$t/q1.json"; cat "$t/q1.json"; } >"$t/stream.json"
  expect "k6 stream with a failed and a passed summary" "$(k6_accepted 0 "$t/stream.json" && echo yes || echo no)" no
  printf '{"commit":"c","samples":[1,2]}\n' >"$t/b-ok.json"
  printf '{"commit":"c","samples":[null]}\n' >"$t/b-null.json"
  expect "bench line" "$(bench_line_ok "$t/b-ok.json" c 2 && echo yes || echo no)" yes
  expect "bench line with a null sample" "$(bench_line_ok "$t/b-null.json" c 1 && echo yes || echo no)" no
  printf '{"commit":"c","samples":[NaN]}\n' >"$t/b-nan.json"
  printf '{"commit":"c","samples":[1e1000]}\n' >"$t/b-inf.json"
  expect "bench line with a NaN sample" "$(bench_line_ok "$t/b-nan.json" c 1 && echo yes || echo no)" no
  expect "bench line with an infinite sample" "$(bench_line_ok "$t/b-inf.json" c 1 && echo yes || echo no)" no
  expect "k6 failed summary" "$(k6_accepted 0 "$t/failed.json" && echo yes || echo no)" no
  mkdir "$t/dest"
  expect "publish over a directory" "$(publish "$t/q1.json" "$t/dest" 2>/dev/null && echo yes || echo no)" no
  expect "publish leaves the directory empty" "$(ls -A "$t/dest")" ''
  expect "publish" "$(publish "$t/q1.json" "$t/new.json" && echo yes || echo no)" yes
  expect "publish never replaces" "$(publish "$t/q2.json" "$t/new.json" 2>/dev/null && echo yes || echo no)" no
  expect "publish keeps the first" "$(cmp -s "$t/q1.json" "$t/new.json" && echo yes || echo no)" yes
  printf 'pf loadavg=0.1 0.2 0.3\npf boinc=paused\npf service=inactive\npf otelcol_contrib=active\npf crowdsec=\npf processes=0\npf cpu=X Y\npf nproc=2\npf mem_total_kib=8\npf kernel=6.1\n' >"$t/pf.txt"
  expect "pf boinc" "$(parse_pf "$t/pf.txt" | jq -c .preflight.boinc)" '"paused"'
  expect "pf services" "$(parse_pf "$t/pf.txt" | jq -c .preflight.services)" '{"otelcol-contrib":"active","crowdsec":""}'
  grep -v '^pf crowdsec=' "$t/pf.txt" >"$t/pf-missing.txt"
  expect "pf without a service state" "$(parse_pf "$t/pf-missing.txt" >/dev/null 2>&1 && echo yes || echo no)" no
  expect "late refusal, aborted" "$(final_status 3 1 aborted 0 1)" 3
  expect "late refusal, lost session" "$(final_status 3 1 aborted 255 1)" 1
  expect "late refusal, NOT clean" "$(final_status 3 1 "NOT clean" 0 1)" 1
  expect "late refusal, no verdict" "$(final_status 3 1 unknown 0 1)" 1
  expect "held command exits 3 without a refusal" "$(final_status 3 1 aborted 0 "")" 1
  expect "refusal before the lock" "$(final_status 3 "" none 0 "")" 3
  expect "published" "$(final_status 0 1 clean 0 "")" 0
  expect "finished but aborted" "$(final_status 0 1 aborted 0 "")" 1
  expect "interrupted" "$(final_status 130 1 aborted 0 "")" 130
  tick() { SECONDS=$((${SECONDS:-0} + $1)); }
  settle_case() (
    local timeout=$1 cost=$2 late=$3 loads
    shift 3
    loads=("$@")
    # Unset SECONDS so only tick moves the fixture clock; tick 0 restarts it as a plain 0.
    unset SECONDS
    tick 0
    rm -rf "$t/settle" && mkdir "$t/settle"
    : >"$t/settle/probes"
    # shellcheck disable=SC2329
    remote() {
      # A settle without its time-left guard would probe forever: end the fixture with a code no real path uses.
      [ "$(wc -l <"$t/settle/probes")" -lt 50 ] || exit 9
      echo >>"$t/settle/probes"
      tick "$cost"
      printf 'load=%s\nservice=inactive\npgrep=1\nprocesses=0\n' "${loads[0]}"
      [ "${#loads[@]}" -eq 1 ] || loads=("${loads[@]:1}")
    }
    # shellcheck disable=SC2329,SC2317
    sleep() { tick $(($1 + late)); }
    work=$t/settle settle_timeout=$timeout settle 2>"$t/settle/err"
  )
  a=0
  settle_case 300 0 0 0.9 0.3 || a=$?
  expect "settle after one poll" "$a $(jq '.settle_wait_s == 10' "$t/settle/start.json")" "0 true"
  a=0
  settle_case 25 0 0 0.8 0.9 || a=$?
  expect "settle timeout" "$a $(grep -c 'refused the run: load 0.9 is above 0.5 after waiting 25 s' "$t/settle/err")" "3 1"
  a=0
  settle_case 300 0 0 0.9 0.5 || a=$?
  expect "settle load at the limit" "$a $(jq '.settle_wait_s == 10' "$t/settle/start.json")" "0 true"
  a=0
  settle_case 21 0 0 0.9 0.9 0.9 0.3 || a=$?
  expect "settle short last sleep" "$a $(jq '.settle_wait_s == 21' "$t/settle/start.json")" "0 true"
  a=0
  settle_case 20 0 0 0.9 0.9 0.3 || a=$?
  expect "settle low reading at the limit" "$a $(jq '.settle_wait_s == 20' "$t/settle/start.json")" "0 true"
  a=0
  settle_case 300 0 0 "" || a=$?
  expect "settle empty load" "$a $(grep -c 'cannot read the load' "$t/settle/err")" "1 1"
  a=0
  settle_case 0 0 0 0.9 || a=$?
  expect "settle timeout 0" "$a $(wc -l <"$t/settle/probes")" "3 1"
  a=0
  settle_case 5 8 0 0.9 0.3 || a=$?
  expect "settle slow probe" "$a $(wc -l <"$t/settle/probes") $(grep -c 'after waiting 8 s' "$t/settle/err")" "3 1 1"
  a=0
  settle_case 5 0 2 0.9 0.5 || a=$?
  expect "settle oversleep" "$a $(wc -l <"$t/settle/probes")" "3 1"
  a=0
  settle_case 300 4 0 0.9 0.3 || a=$?
  expect "settle wait taken at the probe start" "$a $(jq '.settle_wait_s == 14' "$t/settle/start.json")" "0 true"
  expect "steal share without guest time" "$(steal_percent "cpu  100 0 0 0 0 0 0 0 0 0" "cpu  250 0 50 100 0 0 0 100 50 20")" 25
  expect "steal over an empty window" "$(steal_percent "cpu  1 0 0 0 0 0 0 1 0 0" "cpu  1 0 0 0 0 0 0 1 0 0" 2>&1)" null
  expect "result records the steal" "$(
    cmd=bench size=small mode=warm sha=abc runner=r inv=i t0=a t1=b work=$t/sc
    mkdir -p "$work"
    echo '{"preflight":{},"host":{}}' >"$work/pre.json"
    echo '{}' >"$work/start.json"
    echo "cpu  100 0 0 0 0 0 0 0 0 0" >"$work/stat-0"
    echo "cpu  250 0 50 100 0 0 0 100 0 0" >"$work/stat-1"
    set_common
    jq -nc "$COMMON | .steal_percent" "${common[@]}"
  )" 25
  none=0000000000000000000000000000000000000000
  a=0
  b=$("$repo/scripts/oracle2.sh" bench logs ingest --mode warm --size 6h --commit "$none" 2>&1) || a=$?
  expect "6h with bench" "$a $(grep -c 'commit not found locally' <<<"$b")" "2 1"
  a=0
  b=$("$repo/scripts/oracle2.sh" load ingest --mode warm --size 6h --commit "$none" 2>&1) || a=$?
  expect "6h with load" "$a $(grep -c '^usage:' <<<"$b")" "2 1"
  expect "sqlite result name" "$(result_stem abc bench-metrics-rate sqlite 6h cold)" docs/experiments/results/abc/bench-metrics-rate-6h-cold
  expect "parquet result name" "$(result_stem abc bench-metrics-rate parquet 6h cold)" docs/experiments/results/abc/bench-metrics-rate-parquet-6h-cold
  engine_case() {
    local a=0 b want=$1
    shift
    b=$("$repo/scripts/oracle2.sh" "$@" --mode warm --commit "$none" 2>&1) || a=$?
    expect "$want: $*" "$a $(grep -c "$want" <<<"$b")" "2 1"
  }
  engine_case '^usage:' load ingest --engine parquet-compacted
  engine_case '^usage:' load query --engine parquet-merged
  engine_case '^usage:' load ingest --engine duckdb
  engine_case 'commit not found' load ingest --engine sqlite
  engine_case 'commit not found' load mixed --engine parquet
  printf 'pub struct Storage {\n    pub metrics: String,\n}\n' >"$t/config-old.rs"
  printf 'pub struct Storage {\n    pub metrics: String,\n    pub logs: String,\n}\n' >"$t/config-new.rs"
  expect "load config" "$(load_config a b /d sqlite "$t/config-new.rs" | tail -n 2)" $'[storage]\ndata_dir = "/d"'
  expect "parquet load config without the logs key" "$(load_config a b /d parquet "$t/config-old.rs" | tail -n 2)" $'data_dir = "/d"\nmetrics = "parquet"'
  expect "parquet load config without the traces key" "$(load_config a b /d parquet "$t/config-new.rs" | tail -n 2)" $'metrics = "parquet"\nlogs = "parquet"'
  printf 'pub struct Storage {\n    pub metrics: String,\n    pub logs: String,\n    pub traces: String,\n}\n' >"$t/config-traces.rs"
  expect "parquet load config" "$(load_config a b /d parquet "$t/config-traces.rs" | tail -n 3)" $'metrics = "parquet"\nlogs = "parquet"\ntraces = "parquet"'
  engine_case '^usage:' bench traces compact
  engine_case '^usage:' bench traces compact --engine parquet-merged
  engine_case '^usage:' bench traces compact --engine parquet-compacted
  engine_case '^usage:' bench traces ingest --engine parquet-compacted
  engine_case 'commit not found' bench traces ingest --engine parquet
  engine_case 'commit not found' bench traces ingest --engine parquet-merged
  engine_case 'commit not found' bench traces search --engine parquet-compacted
  engine_case 'commit not found' bench traces lookup --engine parquet-merged
  engine_case 'commit not found' bench traces compact --engine parquet
  engine_case '^usage:' bench metrics ingest --engine parquet-compacted
  engine_case '^usage:' bench metrics compact
  engine_case '^usage:' bench metrics compact --engine parquet-compacted
  engine_case '^usage:' bench metrics compact --engine parquet-merged
  engine_case '^usage:' bench logs compact
  engine_case '^usage:' bench logs compact --engine parquet-merged
  engine_case '^usage:' bench logs ingest --engine parquet-compacted
  engine_case 'commit not found' bench logs ingest --engine parquet
  engine_case 'commit not found' bench logs ingest --engine parquet-merged
  engine_case 'commit not found' bench logs text-search --engine parquet-compacted
  engine_case 'commit not found' bench logs compact --engine parquet
  engine_case '^usage:' bench metrics rate --engine duckdb
  engine_case 'commit not found' bench metrics ingest --engine parquet-merged
  engine_case 'commit not found' bench logs ingest --engine sqlite
  engine_case 'commit not found' bench metrics ingest --engine parquet
  engine_case 'commit not found' bench metrics rate --engine parquet-compacted
  engine_case 'commit not found' bench metrics compact --engine parquet
  # Runs run_bench against a fake oracle2 and prints its commands, then the new fields of its result.
  # A fault name makes the fake convert misbehave.
  bench_case() (
    store=${4:-metrics} scenario=$1 engine=$2 mode=$3 runs=2 sha=abc size=small cmd=bench runner=r inv=i profile='' run=/r work=$t/bc
    fault=${5:-}
    rm -rf "$work" && mkdir "$work"
    echo '{"items":5}' >"$work/setup.json"
    case $store in logs) noun="log records" again="logs " ;; traces) noun=spans again="traces " ;; *) noun="metric points" again='' ;; esac
    echo '{"preflight":{},"host":{}}' >"$work/pre.json"
    # shellcheck disable=SC2329
    wrapped() {
      local c=${1#"$TIME "} s=1 extra='' rows=5
      case $1 in
        "sh -c '$MEASURE' measure db/run-1 "*)
          c=${1#"sh -c '$MEASURE' measure db/run-1 "}
          echo "measure: ${c#"$TIME "}" >>"$work/calls"
          echo "1 1 1 1" >"$work/fake-rusage"
          [ "$fault" != rows ] || rows=4
          [ "$fault" = noparquet ] || touch "$work/parquet"
          touch "$work/locks"
          echo "2026-12-10: $rows $noun converted"
          [ "$fault" != exit ]
          return ;;
      esac
      echo "${c#./tinyobserve-storage-bench }" >>"$work/calls"
      case $c in
        "./tinyobserve convert "*)
          echo "2 2 2 2" >"$work/fake-rusage"
          if [ "$fault" = second ]; then echo "2026-12-10: 5 $noun converted"; else echo "2026-12-10: ${again}already converted"; fi
          return ;;
        "rm db/"*.parquet) rm "$work/parquet"; return ;;
        rm*) return 0 ;;
      esac
      case $c in *"--runs 2"*) s=1,2 ;; esac
      case $c in *"--scenario ingest"*"--engine parquet"*) extra=',"append_max_ns":7' ;; esac
      case $c in *--merge-every*) extra=$extra',"merges":3' ;; esac
      printf '{"commit":"abc","samples":[%s],"items":1%s}\n' "$s" "$extra"
    }
    # shellcheck disable=SC2329
    drop() { echo drop >>"$work/calls"; }
    # shellcheck disable=SC2329
    remote() {
      case $1 in
        *find*)
          local db=10 shm="1 $store/2026-12-10.sqlite-shm" pq="7 $store/2026-12-10.parquet" wal="20 $store/2026-12-10.sqlite-wal"
          [ -e "$work/locks" ] || case $fault in
            noshm) shm='' ;;
            newwal) wal='' ;;
          esac
          [ ! -e "$work/locks" ] || case $fault in
            resized) db=11 ;;
            gone) shm='' ;;
            empty) pq="0 $store/2026-12-10.parquet" ;;
            otherday) pq="7 $store/2026-12-11.parquet" ;;
          esac
          printf '%s\n' "$db $store/2026-12-10.sqlite" "$wal" "$shm"
          [ ! -e "$work/locks" ] || printf '0 lock\n0 %s/lock\n' "$store"
          [ ! -e "$work/parquet" ] || echo "$pq"
          [ "$fault" != tmp ] || [ ! -e "$work/locks" ] || echo "5 $store/2026-12-10.parquet.tmp" ;;
        *rusage) if [ -e "$work/fake-rusage" ]; then cat "$work/fake-rusage"; else echo "1 1 1 1"; fi ;;
        *"cat cpu disk")
          printf '%s\n' "cpu  100 0 0 0 0 0 0 0 0 0" "cpu  250 0 50 100 0 0 0 100 0 0"
          [ "$fault" = nosize ] || printf '%s\tdb/run-1\n' 100 250 120 ;;
      esac
    }
    # shellcheck disable=SC2329
    settle() { echo '{}' >"$work/start.json"; }
    # shellcheck disable=SC2329
    cpu_mark() { echo "cpu  0 0 0 0 0 0 0 0 0 0" >"$work/stat-$1"; }
    run_bench
    cat "$work/calls"
    jq -c '[.engine, .setup_command, [.runs[] | if has("append_max_ns") then .append_max_ns else "absent" end]]' "$work/result.json"
  )
  q="--store metrics --scenario rate --data data --commit abc"
  in="--store metrics --scenario ingest --data data"
  co="--store metrics --scenario compact --data data"
  p="--engine parquet"
  expect "sqlite commands" "$(bench_case rate sqlite cold)" "$in --db db --commit abc --runs 1
drop
$q --db db/run-1 --runs 1 --warmup 0
drop
$q --db db/run-1 --runs 1 --warmup 0
[\"sqlite\",\"./tinyobserve-storage-bench $in --db db --commit abc --runs 1\",[\"absent\",\"absent\"]]"
  expect "compacted query commands" "$(bench_case rate parquet-compacted warm)" "$in --db db --commit abc --runs 1 $p
$co --db db/run-1 --commit abc --runs 1 $p
$q $p --db db/run-1 --runs 2
[\"parquet-compacted\",\"./tinyobserve-storage-bench $in --db db --commit abc --runs 1 $p && ./tinyobserve-storage-bench $co --db db/run-1 --commit abc --runs 1 $p\",[\"absent\"]]"
  expect "parquet ingest commands" "$(bench_case ingest parquet warm)" "$in --commit abc $p --db ingest-1 --runs 1
rm -rf ingest-1
$in --commit abc $p --db ingest-2 --runs 1
rm -rf ingest-2
[\"parquet\",null,[7,7]]"
  expect "merged ingest commands" "$(bench_case ingest parquet-merged warm)" "$in --commit abc $p --db ingest-1 --runs 1 --merge-every 4
rm -rf ingest-1
$in --commit abc $p --db ingest-2 --runs 1 --merge-every 4
rm -rf ingest-2
[\"parquet-merged\",null,[7,7]]"
  expect "merged query commands" "$(bench_case rate parquet-merged warm)" "$in --db db --commit abc --runs 1 $p --merge-every 4
$q $p --db db/run-1 --runs 2
[\"parquet-merged\",\"./tinyobserve-storage-bench $in --db db --commit abc --runs 1 $p --merge-every 4\",[\"absent\"]]"
  expect "merges are recorded" "$(jq -c '[.runs[].merges]' "$t/bc/result.json")" '[null]'
  bench_case ingest parquet-merged warm >/dev/null
  expect "ingest merges are recorded" "$(jq -c '[.runs[].merges]' "$t/bc/result.json")" '[3,3]'
  expect "compact commands" "$(bench_case compact parquet cold)" "$in --db compact-1 --commit abc --runs 1 $p
drop
$co --commit abc $p --db compact-1/run-1 --runs 1
rm -rf compact-1
$in --db compact-2 --commit abc --runs 1 $p
drop
$co --commit abc $p --db compact-2/run-1 --runs 1
rm -rf compact-2
[\"parquet\",\"./tinyobserve-storage-bench $in --db compact-1 --commit abc --runs 1 $p\",[\"absent\",\"absent\"]]"
  cv="./tinyobserve convert --config config.toml"
  rm1="rm db/run-1/metrics/2026-12-10.parquet"
  cold="drop
measure: $cv
drop
$cv
$rm1"
  warm="measure: $cv
$cv
$rm1"
  # The last line bench_case prints is checked with the fields below.
  expect "cold convert commands" "$(bench_case convert sqlite cold | sed '$d')" "$cold
$cold"
  u='{"wall_s":1,"user_s":1,"sys_s":1,"max_rss_kib":1}'
  u2='{"wall_s":2,"user_s":2,"sys_s":2,"max_rss_kib":2}'
  files='[{"path":"lock","bytes":0},{"path":"metrics/2026-12-10.parquet","bytes":7},{"path":"metrics/2026-12-10.sqlite","bytes":10},{"path":"metrics/2026-12-10.sqlite-shm","bytes":1},{"path":"metrics/2026-12-10.sqlite-wal","bytes":20},{"path":"metrics/lock","bytes":0}]'
  one="[\"$cv\",[1000000000],5,25,31,7,150,$u,$u2,$files]"
  expect "convert fields" "$(jq -c '[.runs[] | [.command, .samples, .items, .steal_percent, .sqlite_bytes, .parquet_bytes, .disk_growth_bytes, .rusage, .second_rusage, .store_files]]' "$t/bc/result.json")" "[$one,$one]"
  expect "warm convert commands" "$(bench_case convert sqlite warm | sed '$d')" "$warm
$warm"
  for sg in logs traces; do
    bench_case convert sqlite cold "$sg" >/dev/null 2>"$t/conv.err" || true
    expect "convert $sg is published" "$(jq -c '[.store, .items]' "$t/bc/result.json" 2>/dev/null)" "[\"$sg\",5]"
  done
  # Takes a fault and the message it must end with: the status, the message count and whether a result exists.
  fault_case() {
    local a=0
    bench_case convert sqlite cold metrics "$1" >/dev/null 2>"$t/conv.err" || a=$?
    expect "convert fault $1" "$a $(grep -c "$2" "$t/conv.err") $([ -e "$t/bc/result.json" ] && echo yes || echo no)" "1 1 no"
  }
  fault_case exit 'run 1 failed'
  fault_case rows 'run 1 did not convert 5 rows'
  fault_case second 'did not find the day converted'
  fault_case noparquet 'run 1 left unexpected files'
  fault_case tmp 'run 1 left unexpected files'
  fault_case resized 'run 1 left unexpected files'
  fault_case gone 'run 1 left unexpected files'
  fault_case empty 'run 1 left unexpected files'
  fault_case otherday 'run 1 left unexpected files'
  fault_case newwal 'run 1 left unexpected files'
  expect "unexpected files are named" "$(grep -c 'left unexpected files: .*"metrics/2026-12-10.sqlite-wal","bytes":20' "$t/conv.err")" 1
  a=0
  bench_case convert sqlite cold metrics noshm >/dev/null 2>"$t/conv.err" || a=$?
  expect "convert may add the shm file" "$a $(jq -c '[.runs[].sqlite_bytes]' "$t/bc/result.json" 2>/dev/null)" "0 [30,31]"
  fault_case nosize 'cannot compute the disk growth of run 1'
  printf 'cpu\ncpu\n' >"$t/nosize"
  expect "disk growth without a size line" "$(disk_growth "$t/nosize" || echo failed)" failed
  printf 'cpu\ncpu\n100\tdb\ndu:\tdb\n' >"$t/badsize"
  expect "disk growth with a bad size line" "$(disk_growth "$t/badsize" || echo failed)" failed
  # MEASURE for real. The command keeps its bytes until the sampler saw them, for at most 10 s, so a slow host cannot miss them.
  mkdir -p "$t/m/db"
  # The file exists before the first sample, for a du that counts the size of directories.
  touch "$t/m/open" "$t/m/pids" "$t/m/db/f"
  a=0
  (cd "$t/m" && sh -c "$MEASURE" measure db sh -c 'head -c 5000000 /dev/zero >db/f; sleep 1.5; i=0; while ! awk "\$1 >= 5000000 { f = 1 } END { exit !f }" disk && [ $i -lt 100 ]; do sleep 0.1; i=$((i + 1)); done; rm db/f; exit 3') || a=$?
  cat "$t/m/cpu" "$t/m/disk" >"$t/m/out"
  expect "measure" "$a $(grep -c '^cpu ' "$t/m/cpu") $(disk_growth "$t/m/out") $(wc -w <"$t/m/pids")" "3 2 5000000 2"
  a=0
  (cd "$t/m" && sh -c "$MEASURE" measure none touch ran) 2>/dev/null || a=$?
  expect "measure without the directory" "$a $([ -e "$t/m/ran" ] && echo ran || echo "not run")" "1 not run"
  : >"$t/m/pids"
  (cd "$t/m" && exec sh -c "$MEASURE" measure db sleep 6) 2>/dev/null &
  sg=$!
  for ((a = 0; a < 100; a++)); do
    [ ! -s "$t/m/pids" ] || break
    sleep 0.1
  done
  local sampler='' cpid=''
  read -r sampler cpid <"$t/m/pids" || true
  a="$(kill -0 "$sampler" 2>/dev/null && echo alive || echo gone)"
  rm "$t/m/open"
  for ((b = 0; b < 40; b++)); do
    kill -0 "$sampler" 2>/dev/null || break
    sleep 0.1
  done
  a="$a $(kill -0 "$sampler" 2>/dev/null && echo alive || echo gone) $(kill -0 "$cpid" 2>/dev/null && echo alive || echo gone)"
  expect "the sampler ends with the run" "$a" "alive gone alive"
  kill "$cpid" 2>/dev/null || true
  wait "$sg" || true
  ci_case() (
    store=logs sha=abc work=$t/ci
    rm -rf "$work" && mkdir -p "$work/remote/data" "$work/release/usr/bin"
    printf '#!/bin/sh\nmkdir -p db/run-1\necho '\''%s'\''\n' "$1" >"$work/remote/tinyobserve-storage-bench"
    chmod +x "$work/remote/tinyobserve-storage-bench"
    echo bin >"$work/release/usr/bin/tinyobserve"
    convert_input
  )
  has() { local f; for f; do if [ -e "$t/ci/remote/$f" ]; then printf '%s=1 ' "$f"; else printf '%s=0 ' "$f"; fi; done; }
  a=0
  ci_case '{"commit":"abc","samples":[1],"items":5}' || a=$?
  expect "convert input" "$a $(has db/run-1 data tinyobserve-storage-bench tinyobserve)" "0 db/run-1=1 data=0 tinyobserve-storage-bench=0 tinyobserve=1 "
  expect "convert config" "$(cat "$t/ci/remote/config.toml" 2>/dev/null)" '[ingest]
tokens = ["unused"]

[storage]
data_dir = "db/run-1"
logs = "parquet"'
  a=0
  ci_case '{}' 2>/dev/null || a=$?
  expect "convert input with a bad bench line" "$a $(has data)" "1 data=1 "
  for sg in logs metrics traces; do
    engine_case 'commit not found' bench "$sg" convert
  done
  engine_case '^usage:' bench metrics convert --engine parquet
  engine_case '^usage:' bench metrics convert --profile
  printf 'bench \n\t55 leaf_a\n\t56 <[u8; 32] as X>::f\n\t57 main\n\nbench \n\t55 leaf_a\n\t56 <[u8; 32] as X>::f\n\t57 main\n\nbench \n\t55 [unknown]\n\t56 <impl X for Y>::run\n\t57 main\n\na;b \n\t55 leaf_a\n' >"$t/perf.txt"
  expect "fold" "$(awk "$FOLD" "$t/perf.txt" | LC_ALL=C sort)" 'a:b;leaf_a 1
bench;main;<[u8: 32] as X>::f;leaf_a 2
bench;main;<impl X for Y>::run;[unknown] 1'
  printf 'c;a;b 3\nc;a 1\nc;b;b 1\n' >"$t/shares.folded"
  expect "shares" "$(shares "$t/shares.folded")" '  0.0% 100.0% c
 20.0%  80.0% a
 80.0%  80.0% b'
  a=0
  b=$("$repo/scripts/oracle2.sh" bench logs ingest --mode warm --profile --commit 0000000000000000000000000000000000000000 2>&1) || a=$?
  expect "profile flag" "$a $(grep -c 'commit not found locally' <<<"$b")" "2 1"
  a=0
  "$repo/scripts/oracle2.sh" load ingest --mode warm --profile >"$t/pl.out" 2>&1 || a=$?
  expect "profile flag with load" "$a $(grep -c '^usage:' "$t/pl.out")" "2 1"
  printf '12.34 10.00 1.50 204800\n' >"$t/ru.txt"
  expect "rusage" "$(rusage_json "$t/ru.txt")" '{"wall_s":12.34,"user_s":10,"sys_s":1.5,"max_rss_kib":204800}'
  printf '1.23 1.00 0.12\n' >"$t/ru3.txt"
  expect "rusage of a truncated line" "$(rusage_json "$t/ru3.txt" >/dev/null 2>&1 && echo yes || echo no)" no
  expect "rusage of an empty file" "$(rusage_json /dev/null >/dev/null 2>&1 && echo yes || echo no)" no
  printf 'Command exited with non-zero status 1\n12.34 10.00 1.50 204800\n' >"$t/ru2.txt"
  expect "rusage after a status line" "$(rusage_json "$t/ru2.txt")" '{"wall_s":12.34,"user_s":10,"sys_s":1.5,"max_rss_kib":204800}'
  bu() { printf '%s' "$1" | jq -c "${JQ_LIB}bench_usage | [[.cpu_percent.median, .cpu_percent.min, .cpu_percent.max], [.max_rss_kib.median, .max_rss_kib.min, .max_rss_kib.max]] | map(map(if type == \"number\" then . + 0 else . end))"; }
  expect "bench usage" "$(bu '[{"rusage":{"wall_s":10,"user_s":8,"sys_s":2,"max_rss_kib":100}},{"rusage":{"wall_s":10,"user_s":4,"sys_s":1,"max_rss_kib":300}}]')" '[[75,50,100],[200,100,300]]'
  expect "bench usage with a zero wall time" "$(bu '[{"rusage":{"wall_s":0,"user_s":0,"sys_s":0,"max_rss_kib":100}},{"rusage":{"wall_s":10,"user_s":4,"sys_s":1,"max_rss_kib":300}}]')" '[[null,null,null],[200,100,300]]'
  printf '32768 run-1/logs/x.sqlite-wal\n4096 run-1/logs/x.sqlite\n1 a b\n' >"$t/files.txt"
  expect "store files" "$(files_json "$t/files.txt")" '[{"path":"a b","bytes":1},{"path":"run-1/logs/x.sqlite","bytes":4096},{"path":"run-1/logs/x.sqlite-wal","bytes":32768}]'
  printf 'ticks=1000\nclk=100\nhwm=5000\n' >"$t/pa.txt"
  printf 'ticks=2500\nclk=100\nhwm=8000\n' >"$t/pb.txt"
  expect "server usage" "$(server_usage "$t/pa.txt" "$t/pb.txt")" '{"cpu_s":15,"max_rss_kib":8000}'
  printf 'cpu  0 0 0 0 0 0 0 0 0 0\n' >"$t/ca.txt"
  printf 'cpu  100 0 100 700 100 0 0 0 0 0\n' >"$t/cb.txt"
  expect "k6 host cpu" "$(host_cpu "$t/ca.txt" "$t/cb.txt" 4)" '{"nproc":4,"cpu_percent":20}'
  for a in 0 4; do jq -c --argjson d "$a" '.dropped_iterations = $d' "$t/q1.json" >"$t/d$a.json"; done
  { load_line "c" "$t/d0.json"; load_line "c" "$t/d4.json"; } >"$t/d.jsonl"
  expect "dropped iterations" "$(jq -sc "${JQ_LIB}summarize | .dropped_iterations" "$t/d.jsonl")" '{"median":2,"min":0,"max":4}'
  expect "dropped iterations absent" "$(jq -c '.dropped_iterations' <<<"$k")" '{"median":null,"min":null,"max":null}'
  printf 'usage_usec 30000000\nuser_usec 1\n' >"$t/k6a.stat"
  expect "k6 cpu" "$(k6_cpu "$t/k6a.stat" 30 4)" '{"cpu_s":30,"cpu_percent":25}'
  printf 'user_usec 1\nsystem_usec 2\n' >"$t/k6b.stat"
  if k6_cpu "$t/k6b.stat" 30 4 >/dev/null 2>&1; then echo "check failed: k6 cpu without usage_usec must fail" >&2; fail=1; fi
  if k6_cpu "$t/none.stat" 30 4 >/dev/null 2>&1; then echo "check failed: k6 cpu without a stat file must fail" >&2; fail=1; fi
  expect "load line k6" "$(load_line c "$t/q1.json" null '{"nproc":4,"cpu_percent":40}' '{"cpu_s":3,"cpu_percent":10}' | jq -c '[.k6, .k6_host.cpu_percent]')" '[{"cpu_s":3,"cpu_percent":10},40]'
  lu() { printf '%s' "$1" | jq -c "${JQ_LIB}load_usage | [.server_cpu_percent.median, .server_max_rss_kib.median, .k6_host_cpu_percent.median, .k6_cpu_percent.median]"; }
  lr() { printf '[{"summary":{"scenario":"%s","duration_seconds":30},"server":{"cpu_s":30,"max_rss_kib":10},"k6":{"cpu_s":6,"cpu_percent":5},"k6_host":{"nproc":4,"cpu_percent":40}},{"summary":{"scenario":"%s","duration_seconds":30},"server":{"cpu_s":45,"max_rss_kib":30},"k6":{"cpu_s":12,"cpu_percent":10},"k6_host":{"nproc":4,"cpu_percent":60}}]' "$1" "$1"; }
  expect "load usage" "$(lu "$(lr ingest)")" '[125,20,50,7.5]'
  expect "load usage for query has no server cpu" "$(lu "$(lr query)")" '[null,20,50,7.5]'
  sweep_case() (
    local sw=$t/sweep n
    mkdir -p "$sw"/tinyobserve-run.{dead,live,nopid,noexec,noprobe,nopidread,rmfail,stale,stuck,zlast}
    sh -c 'exit 0' &
    wait $!
    echo $! >"$t/sweep.dead"
    for n in dead noexec noprobe rmfail stale stuck zlast; do echo $! >"$sw/tinyobserve-run.$n/pid"; done
    for n in dead noexec noprobe stale stuck; do : >"$sw/tinyobserve-run.$n/tunnel.sock"; done
    echo $$ >"$sw/tinyobserve-run.live/pid"
    echo $! >"$sw/tinyobserve-run.nopidread/pid"
    chmod 000 "$sw/tinyobserve-run.nopidread/pid"
    # shellcheck disable=SC2329,SC2317
    ssh() {
      echo "$*" >>"$t/sweep.ssh"
      case $* in
        *stuck*"-O exit"*) return 1 ;;
        *stale*"-O check"*) echo "Control socket connect($2): Connection refused" >&2 && return 255 ;;
        *noexec*"-O check"*) echo "/no/helper: No such file or directory" >&2 && return 255 ;;
        *noprobe*"-O check"*) echo "command-line: bad configuration option" >&2 && return 255 ;;
      esac
    }
    # shellcheck disable=SC2329,SC2317
    rm() {
      case $* in *rmfail*) return 1 ;; esac
      command rm "$@"
    }
    TMPDIR=$sw sweep 2>"$t/sweep.err"
    echo 0 >"$t/sweep.rc"
  )
  sweep_case &
  wait $! || true
  dead=$(cat "$t/sweep.dead")
  kept() {
    local n
    for n; do if [ -e "$t/sweep/tinyobserve-run.$n" ]; then printf 1; else printf 0; fi; done
  }
  expect "sweep removes dead runs" "$(kept dead stale zlast) $(grep -c "removed the work directory and tunnel of a killed run (pid $dead)" "$t/sweep.err")" "000 $((3 + root))"
  expect "sweep closes its tunnel once" "$(grep -c "dead/tunnel.sock -O exit" "$t/sweep.ssh")" 1
  expect "sweep keeps a live and a pid-less run" "$(kept live nopid)" 11
  expect "sweep keeps a run whose tunnel stays open" "$(kept stuck) $(grep -c 'tunnel of a killed run (pid [0-9]*) could not be closed' "$t/sweep.err")" "1 1"
  expect "sweep removes a run with a stale socket" "$(grep -c 'stale/tunnel.sock -o LogLevel=ERROR -O check' "$t/sweep.ssh") $(grep -c 'stale/tunnel.sock -O exit' "$t/sweep.ssh")" "1 0"
  expect "sweep survives a directory it cannot remove" "$(cat "$t/sweep.rc" 2>/dev/null) $(kept rmfail) $(grep -c 'could not remove .*rmfail' "$t/sweep.err")" "0 1 1"
  expect "sweep keeps a run whose tunnel it cannot probe" "$(kept noprobe noexec) $(grep -c 'could not check the tunnel of a killed run (pid [0-9]*), kept' "$t/sweep.err")" "11 2"
  expect "sweep skips an unreadable pid file and goes on" "$(kept nopidread zlast)" "$(if [ "$root" = 1 ]; then echo 00; else echo 10; fi)"
  expect "sweep forces the diagnostic of a check" "$(grep -c -- '-O check' "$t/sweep.ssh") $(grep -c -- '-o LogLevel=ERROR -O check' "$t/sweep.ssh")" "5 5"
  expect "mocks removed" "$(type -t sleep) $(type -t ssh) $(type -t rm)" "$mocks"
  case $SUPERVISOR$WRAP$PROC$FOLD$MEASURE in *"'"*) expect "no single quote in the remote scripts" found none ;; esac
  [ "$fail" -eq 0 ] || exit 1
  echo "check passed"
  exit 0
}

# Runs on oracle2 only, as one ssh command, and fails when the lock connection is gone.
remote() {
  if [ -n "$lock_pid" ] && ! kill -0 "$lock_pid" 2>/dev/null; then
    echo "lock connection lost" >&2
    return 1
  fi
  local st=0
  "${SSH[@]}" "$HOST" "$@" </dev/null 7>&- &
  child=$!
  wait "$child" || st=$?
  child=
  return "$st"
}
wrapped() { remote "sh -c '$WRAP' wrap $run $1"; }
drop() { wrapped "$DROP" || die "cache drop failed"; }
kv() { x sed -n "s/^$1=//p" "$2"; }

release() {
  [ -z "$released" ] || return 0
  released=1
  if [ "${1:-}" != finish ]; then exec 7>&-; fi
  if [ -n "$k6_pid" ]; then
    kill -TERM "$k6_pid" 2>/dev/null || true
    wait "$k6_pid" 2>/dev/null || true
  fi
  if [ -n "$tunnel_open" ]; then
    ssh -S "$work/tunnel.sock" -O exit "$HOST" </dev/null >/dev/null 2>&1 7>&- || true
  fi
  [ -n "$lock_pid" ] || return 0
  if [ "${1:-}" = finish ]; then echo finish >&7 || true; fi
  exec 7>&-
  local n last
  for ((n = 0; n < release_wait; n++)); do
    kill -0 "$lock_pid" 2>/dev/null || break
    sleep 1
  done
  kill "$lock_pid" 2>/dev/null || true
  wait "$lock_pid" || lock_status=$?
  lock_pid=
  [ -n "$held" ] || return 0
  last=$(tail -n 1 "$work/lock.out") || true
  if [ "$lock_status" -eq 0 ] && [ "$last" = clean ]; then
    verdict=clean
  elif [ "$last" = "NOT clean" ] || [ "$last" = aborted ]; then
    verdict=$last
  else
    verdict=unknown
    log "no verdict from the supervisor; the lock file now reads: $("${SSH[@]}" "$HOST" "flock -w 120 $LOCK cat $LOCK" </dev/null 2>&1 || true)"
  fi
  if [ "$verdict" != clean ]; then tail -n 20 "$work/lock.out" >&2 || true; fi
  log "verdict: $verdict"
}

# Prints the exit status of a run: a held run that is not clean exits 1, and a refusal at the wait
# exits 3 only after the supervisor ended successfully with the verdict aborted (ADR 0049).
final_status() {
  [ -n "$2" ] || { echo "$1"; return 0; }
  case $1:$3:$4:$5 in
    0:clean:*) echo 0 ;;
    0:*) echo 1 ;;
    3:aborted:0:1) echo 3 ;;
    3:*) echo 1 ;;
    *) echo "$1" ;;
  esac
}

on_exit() {
  local status=$?
  set +e
  if [ -z "$released" ]; then exec 7>&-; fi
  if [ -n "$child" ]; then
    local n
    pkill -TERM -P "$child" 2>/dev/null
    kill -TERM "$child" 2>/dev/null
    for ((n = 0; n < 10; n++)); do
      kill -0 "$child" 2>/dev/null || break
      sleep 0.5
    done
    pkill -KILL -P "$child" 2>/dev/null
    kill -KILL "$child" 2>/dev/null
    wait "$child" 2>/dev/null
    child=
  fi
  release
  if [ -n "$staged" ]; then rm -f -- "$staged"; fi
  if [ -n "$work" ]; then rm -rf -- "$work"; fi
  status=$(final_status "$status" "$held" "$verdict" "$lock_status" "$refused")
  exit "$status"
}

# Turns the supervisor's pf lines into the preflight and host facts; fails when one is missing.
parse_pf() {
  x sed -n 's/^pf //p' "$1" | x jq -Rn '
    [inputs | capture("^(?<k>[^=]+)=(?<v>.*)$") | {(.k): .v}] | add as $p
    | (["loadavg", "service", "processes", "boinc", "otelcol_contrib", "crowdsec", "cpu", "nproc", "mem_total_kib", "kernel"] | map(select($p[.] == null))) as $missing
    | if ($missing | length) > 0 then error("missing " + ($missing | join(","))) else . end
    | {preflight: {loadavg: ($p.loadavg | split(" ") | map(tonumber)), service: $p.service, processes: ($p.processes | tonumber), boinc: $p.boinc,
         services: {"otelcol-contrib": $p.otelcol_contrib, crowdsec: $p.crowdsec}},
       host: {name: "oracle2", cpu: $p.cpu, nproc: ($p.nproc | tonumber), mem_total_kib: ($p.mem_total_kib | tonumber), kernel: $p.kernel}}
  '
}

# Ingests the SQLite day on the workstation, so that oracle2 only converts it.
convert_input() {
  (cd "$work/remote" && sh -c "$(untimed ingest db)") >"$work/setup.json" || die "setup failed"
  bench_line_ok "$work/setup.json" "$sha" 1 || die "setup printed output that is not one result line: $(x head -c 300 "$work/setup.json")"
  rm -rf "$work/remote/data" "$work/remote/tinyobserve-storage-bench"
  cp "$work/release/usr/bin/tinyobserve" "$work/remote/"
  printf '[ingest]\ntokens = ["unused"]\n\n[storage]\ndata_dir = "db/run-1"\n%s = "parquet"\n' "$store" >"$work/remote/config.toml"
}

lock_start() {
  mkfifo "$work/lock.in"
  "${SSH[@]}" "$HOST" \
    "sh -c '$SUPERVISOR' supervisor $sha12 $mode" \
    <"$work/lock.in" >"$work/lock.out" 2>"$work/lock.err" &
  lock_pid=$!
  exec 7>"$work/lock.in"
  local n st=0
  for ((n = 0; n < 60; n++)); do
    x grep -Eq '^(held |busy$|refused )' "$work/lock.out" && break
    kill -0 "$lock_pid" 2>/dev/null || break
    x sleep 1
  done
  if x grep -q '^busy$' "$work/lock.out"; then
    die "oracle2 is busy: a run holds the lock since $(x sed -n 2p "$work/lock.out"); measurements on oracle2 never overlap. Wait for it to finish." 3
  fi
  if x grep -q '^refused ' "$work/lock.out"; then
    for ((n = 0; n < 120; n++)); do
      kill -0 "$lock_pid" 2>/dev/null || break
      x sleep 1
    done
    if kill -0 "$lock_pid" 2>/dev/null; then
      kill -TERM "$lock_pid" 2>/dev/null || true
      for ((n = 0; n < 5; n++)); do
        kill -0 "$lock_pid" 2>/dev/null || break
        x sleep 1
      done
      kill -KILL "$lock_pid" 2>/dev/null || true
    fi
    wait "$lock_pid" || st=$?
    lock_pid=
    x sed -n 's/^pf /  /p' "$work/lock.out" >&2
    if [ "$st" -ne 3 ] || [ "$(x tail -n 1 "$work/lock.out")" = "NOT clean" ]; then
      x cat "$work/lock.out" >&2
      die "oracle2 refused the run and was not reported clean" 1
    fi
    die "oracle2 refused the run: $(x sed -n 's/^refused //p' "$work/lock.out")" 3
  fi
  run=$(x sed -n 's/^held //p' "$work/lock.out")
  if ! [[ $run =~ $RUN_RE ]]; then
    x cat "$work/lock.err" >&2
    die "no usable answer from the oracle2 supervisor"
  fi
  held=1
  parse_pf "$work/lock.out" >"$work/pre.json" || die "the preflight report is incomplete"
  log "lock held (ssh pid $lock_pid)"
}

# Waits, with the lock held, for the load to settle and checks again that nothing runs, right before the first measured run (ADR 0049).
settle() {
  local begin=$SECONDS waited left load='' service procs pg
  while :; do
    waited=$((SECONDS - begin))
    if [ -n "$load" ] && [ "$waited" -gt "$settle_timeout" ]; then
      refused=1
      die "oracle2 refused the run: load $load is above $MAX_LOAD after waiting $waited s" 3
    fi
    remote "$STATE" >"$work/state" || die "cannot read the state of oracle2"
    load=$(kv load "$work/state")
    service=$(kv service "$work/state")
    procs=$(kv processes "$work/state")
    pg=$(kv pgrep "$work/state")
    { [ "$pg" = 1 ] && [ "$procs" = 0 ] && { [ "$service" = inactive ] || [ "$service" = failed ]; }; } ||
      die "oracle2 changed since the preflight: service=$service processes=$procs"
    [[ $load =~ ^[0-9]+([.][0-9]+)?$ ]] || die "cannot read the load of oracle2"
    if x awk -v a="$load" -v m="$MAX_LOAD" 'BEGIN { exit !(a <= m) }'; then
      x jq -n --argjson l "$load" --arg s "$service" --argjson w "$waited" \
        '{loadavg_at_start: $l, service_at_start: $s, processes_at_start: 0, settle_wait_s: $w}' >"$work/start.json"
      return 0
    fi
    left=$((settle_timeout - (SECONDS - begin)))
    if [ "$left" -le 0 ]; then
      refused=1
      die "oracle2 refused the run: load $load is above $MAX_LOAD after waiting $((SECONDS - begin)) s" 3
    fi
    log "load $load is above $MAX_LOAD, waiting"
    x sleep $((left < 10 ? left : 10))
  done
}

# Reads oracle2's CPU counters into the work directory; the pair of marks of a window gives its steal share.
cpu_mark() { remote "head -n 1 /proc/stat" >"$work/stat-$1" || die "cannot read /proc/stat on oracle2"; }

set_common() {
  local steal
  steal=$(steal_percent "$(x cat "$work/stat-0")" "$(x cat "$work/stat-1")") || die "cannot compute the steal of oracle2"
  common=(--arg kind "$cmd" --arg size "$size" --arg mode "$mode" --arg commit "$sha" --arg runner "$runner" --arg inv "${inv% }"
    --argjson max "$MAX_LOAD" --argjson steal "$steal" --slurpfile pre "$work/pre.json" --slurpfile start "$work/start.json" --arg t0 "$t0" --arg t1 "$t1")
}

bench_one() {
  local cmd="$base $1" usage files wrap
  wrap="$TIME $cmd"
  if [ "$mode" = cold ]; then drop; fi
  if [ -n "$profile" ]; then
    profiled=$2
    wrap="sh -c \"$PERF -o perf-$2.data -- setpriv --reuid=\$(id -u) --regid=\$(id -g) --init-groups $cmd; exit\""
  fi
  wrapped "$wrap" >"$work/b.out" || die "run $2 failed: $cmd"
  if ! bench_line_ok "$work/b.out" "$sha" "$3"; then
    die "run $2 printed output that is not one result line with $3 sample(s): $(x head -c 300 "$work/b.out")"
  fi
  [ -z "$profile" ] || return 0
  read_rusage "$2"
  files=null
  [ -z "${4:-}" ] || list_files "$2" "$4"
  x jq -c --arg c "$cmd" --argjson u "$usage" --argjson f "$files" \
    '{command: $c, samples, items, rusage: $u, store_files: $f} + with_entries(select((.key | test("^(append_max|merge)")) and .value != null))' "$work/b.out" >>"$work/runs.jsonl"
}

# Takes a run number and a path in the run directory: sets files to the [{path, bytes}] under it.
list_files() {
  remote "cd $run && find $2 -type f -printf \"%s %P\\n\"" >"$work/files" || die "cannot list the store files of run $1"
  files=$(files_json "$work/files") || die "cannot read the store files of run $1"
}

# Takes a run number: sets usage to the resource use of its last timed command.
read_rusage() {
  remote "cat $run/rusage" >"$work/rusage" || die "cannot read the resource use of run $1"
  usage=$(rusage_json "$work/rusage") || die "run $1 left no usable resource use"
}

# Takes the two cpu lines and the du lines of MEASURE: the largest size minus the first one.
disk_growth() {
  x awk 'NR > 2 && $1 !~ /^[0-9]+$/ { bad = 1 } NR == 3 { b = m = $1 } NR > 3 && $1 > m { m = $1 }
    END { if (bad || NR < 3) exit 1; print m - b }' "$1"
}

# Converts the day, converts it again while it is converted, and removes the Parquet file for the next run.
convert_one() {
  local cmd="./tinyobserve convert --config config.toml" rows files before usage first steal growth sizes
  rows=$(x jq .items "$work/setup.json")
  list_files "$1" db/run-1
  before=$files
  if [ "$mode" = cold ]; then drop; fi
  wrapped "sh -c '$MEASURE' measure db/run-1 $TIME $cmd" >"$work/b.out" || die "run $1 failed: $cmd"
  x grep -qxE "$DAY: $rows [a-z ]+ converted" "$work/b.out" || die "run $1 did not convert $rows rows: $(x head -c 300 "$work/b.out")"
  read_rusage "$1"
  first=$usage
  remote "cd $run && cat cpu disk" >"$work/measure" || die "cannot read the measurements of run $1"
  steal=$(steal_percent "$(x sed -n 1p "$work/measure")" "$(x sed -n 2p "$work/measure")") || die "cannot compute the steal of run $1"
  growth=$(disk_growth "$work/measure") || die "cannot compute the disk growth of run $1"
  if [ "$mode" = cold ]; then drop; fi
  wrapped "$TIME $cmd" >"$work/b.out" || die "run $1 failed the second time: $cmd"
  x grep -qxE "$DAY: ([a-z]+ )?already converted" "$work/b.out" || die "run $1: the second run did not find the day converted"
  read_rusage "$1"
  list_files "$1" db/run-1
  # New lock files are expected, and the -shm of the day, which SQLite adds beside a -wal left without one.
  # Anything else new, gone or resized is not.
  sizes=$(x jq -nc --argjson b "$before" --argjson a "$files" --arg p "$store/$DAY.parquet" --arg shm "$store/$DAY.sqlite-shm" '
    ($a - $b | map(select(.path != $shm and (.path | test("(^|/)lock$") | not)))) as $new
    | if ($b - $a) == [] and ($new | length) == 1 and $new[0].path == $p and $new[0].bytes > 0
      then {sqlite_bytes: ($b | map(.bytes) | add), parquet_bytes: $new[0].bytes} else error("unexpected files") end') ||
    die "run $1 left unexpected files: $(x jq -nc --argjson b "$before" --argjson a "$files" '($a - $b) + ($b - $a)')"
  wrapped "rm db/run-1/$store/$DAY.parquet" || die "cannot remove the Parquet file of run $1"
  x jq -nc --arg c "$cmd" --argjson r "$rows" --argjson u "$first" --argjson s "$steal" --argjson g "$growth" \
    --argjson b "$sizes" --argjson u2 "$usage" --argjson f "$files" \
    '{command: $c, samples: [$u.wall_s * 1e9 | round], items: $r, rusage: $u, steal_percent: $s} + $b
      + {disk_growth_bytes: $g, second_rusage: $u2, store_files: $f}' >>"$work/runs.jsonl"
}

# Turns the perf data of the bench runs into the folded stacks and the shares file; perf runs under the lock, inside the admission wrapper (ADR 0052).
profile_report() {
  local n samples
  for ((n = 1; n <= profiled; n++)); do
    wrapped "sh -c \"sudo -n timeout 900 perf script -i perf-$n.data -F comm,ip,sym >>perf.txt; exit\"" || die "perf script failed for run $n"
  done
  wrapped "awk '$FOLD' perf.txt" >"$work/profile.raw" || die "cannot fold the profile"
  x env LC_ALL=C sort "$work/profile.raw" >"$work/profile.folded"
  [ -s "$work/profile.folded" ] || die "the profile has no samples"
  samples=$(x awk '{ s += $NF } END { print s + 0 }' "$work/profile.folded")
  {
    echo "# invocation: ${inv% }"
    echo "# commit: $sha"
    echo "# runner_commit: $runner"
    echo "# host: $HOST"
    echo "# command: $PERF"
    echo "# samples: $samples"
    echo "# A profiled run is not a measurement (ADR 0052)"
    echo "# self% total% function"
    shares "$work/profile.folded"
  } >"$work/profile.txt"
}

# Takes a scenario and a --db directory: the command of an untimed step.
untimed() {
  local every=
  [ "$1" != ingest ] || every=$merging
  echo "./tinyobserve-storage-bench --store $store --scenario $1 --data data --db $2 --commit $sha --runs 1$flag$every"
}

run_bench() {
  local i compaction stored=
  flag='' merging=''
  [ "$engine" = sqlite ] || flag=" --engine parquet"
  # The files a query opens depend on when the last merge ran, so they are recorded.
  if [ "$engine" = parquet-merged ]; then merging=" --merge-every 4" stored=db/run-1; fi
  base="./tinyobserve-storage-bench --store $store --scenario $scenario --data data --commit $sha$flag"
  setup=
  case $scenario in
    ingest) ;;
    # Each compact run ingests its own store; only the first command is recorded.
    compact) setup=$(untimed ingest compact-1) ;;
    # Recorded only: convert_input ran it on the workstation.
    convert) setup=$(untimed ingest db) ;;
    *)
      setup=$(untimed ingest db)
      wrapped "$setup" >/dev/null || die "setup failed"
      if [ "$engine" = parquet-compacted ]; then
        compaction=$(untimed compact db/run-1)
        wrapped "$compaction" >/dev/null || die "setup failed"
        setup="$setup && $compaction"
      fi
      ;;
  esac
  settle
  t0=$(x date -u +%Y-%m-%dT%H:%M:%SZ)
  cpu_mark 0
  : >"$work/runs.jsonl"
  if [ "$scenario" = ingest ]; then
    for ((i = 1; i <= runs; i++)); do
      bench_one "--db ingest-$i --runs 1$merging" "$i" 1 "ingest-$i"
      wrapped "rm -rf ingest-$i" || die "cannot remove ingest-$i"
    done
  elif [ "$scenario" = compact ]; then
    for ((i = 1; i <= runs; i++)); do
      wrapped "$(untimed ingest "compact-$i")" >/dev/null || die "setup failed"
      bench_one "--db compact-$i/run-1 --runs 1" "$i" 1 "compact-$i"
      wrapped "rm -rf compact-$i" || die "cannot remove compact-$i"
    done
  elif [ "$scenario" = convert ]; then
    for ((i = 1; i <= runs; i++)); do convert_one "$i"; done
  elif [ "$mode" = warm ]; then
    bench_one "--db db/run-1 --runs $runs" 1 "$runs" "$stored"
  else
    for ((i = 1; i <= runs; i++)); do bench_one "--db db/run-1 --runs 1 --warmup 0" "$i" 1 "$stored"; done
  fi
  if [ -n "$profile" ]; then profile_report; return 0; fi
  cpu_mark 1
  t1=$(x date -u +%Y-%m-%dT%H:%M:%SZ)
  set_common
  x jq -s "$JQ_LIB$BENCH_RESULT" "${common[@]}" --arg store "$store" --arg engine "$engine" --arg scenario "$scenario" \
    --argjson dstart "$DATASET_START" --arg setup "$setup" "$work/runs.jsonl" >"$work/result.json" || die "cannot aggregate the result"
}

# Every authenticated query endpoint is a POST of a JSON body; dashboards answers 200 on an empty store.
api() { x curl --max-time 2 -o /dev/null -X POST -H 'Content-Type: application/json' --data '{}' -H "@$work/api.header" "$@" "http://127.0.0.1:$TUNNEL_API/api/dashboards"; }

start_server() {
  remote "cd $run && { sh -c '$WRAP' wrap $run nohup ./tinyobserve --config config.toml >tinyobserve.log 2>&1 </dev/null & echo \$! >server.pid; }" ||
    die "cannot start tinyobserve"
}
stop_server() {
  remote "cd $run && { $STOP; }" || die "tinyobserve did not stop"
  wrapped "rm -rf store server.pid" || die "cannot reset the store"
}
await_ready() {
  local n code
  for ((n = 0; n < 30; n++)); do
    remote "cd $run && kill -0 \$(cat server.pid)" || {
      remote "tail -n 20 $run/tinyobserve.log" >&2 || true
      die "tinyobserve exited during startup"
    }
    code=$(api -s -w '%{http_code}' 2>/dev/null || true)
    if [ "$code" = 200 ]; then
      remote "cd $run && kill -0 \$(cat server.pid)" && return 0
      break
    fi
    x sleep 1
  done
  remote "tail -n 20 $run/tinyobserve.log" >&2 || true
  die "tinyobserve did not become ready"
}

# Samples the server's CPU ticks and peak RSS on oracle2 and the workstation's CPU counters.
sample_server() {
  remote "cd $run && { $PROC; }" >"$work/proc-$1-$2" || die "cannot sample tinyobserve"
  x sed -n 1p /proc/stat >"$work/cpu-$1-$2"
  x cut -d " " -f 1 /proc/uptime >"$work/wall-$1-$2"
}

run_load() {
  local i k6_status server k6host k6wall k6
  x ssh -o BatchMode=yes -o ConnectTimeout=15 -o ExitOnForwardFailure=yes -f -N -M -S "$work/tunnel.sock" \
    -L "127.0.0.1:$TUNNEL_INGEST:127.0.0.1:$REMOTE_INGEST" -L "127.0.0.1:$TUNNEL_API:127.0.0.1:$REMOTE_API" "$HOST" || die "cannot open the tunnel"
  tunnel_open=1
  start_server
  await_ready
  for _ in 1 2 3 4 5; do
    reply=$(api -sS -w '%{http_code} %{time_total}') || die "probe request failed"
    [ "${reply%% *}" = 200 ] || die "probe request answered ${reply%% *}"
    echo "${reply#* }" >>"$work/probe.txt"
  done
  stop_server
  x jq -s "$JQ_LIB"'map(. * 1000) | stats(false)' "$work/probe.txt" >"$work/probe.json"
  settle
  t0=$(x date -u +%Y-%m-%dT%H:%M:%SZ)
  cpu_mark 0
  : >"$work/runs.jsonl"
  for ((i = 1; i <= runs; i++)); do
    if [ "$mode" = cold ]; then drop; fi
    start_server
    await_ready
    sample_server a "$i"
    (
      cd "$work" &&
        START=$load_start INGEST_TOKEN=$ingest_token API_TOKEN=$api_token \
          INGEST_URL="http://127.0.0.1:$TUNNEL_INGEST" API_URL="http://127.0.0.1:$TUNNEL_API" \
          exec "$repo/scripts/load.sh" "$scenario" data "out-$i"
    ) 7>&- >&2 &
    k6_pid=$!
    k6_status=0
    wait "$k6_pid" || k6_status=$?
    k6_pid=
    k6_accepted "$k6_status" "$work/out-$i/$scenario.json" || die "run $i failed: k6 exited $k6_status"
    sample_server b "$i"
    server=$(server_usage "$work/proc-a-$i" "$work/proc-b-$i") || die "cannot compute the server usage of run $i"
    k6host=$(host_cpu "$work/cpu-a-$i" "$work/cpu-b-$i" "$(nproc)") || die "cannot compute the workstation CPU of run $i"
    k6wall=$(x jq -nr --rawfile a "$work/wall-a-$i" --rawfile b "$work/wall-b-$i" '($b | rtrimstr("\n") | tonumber) - ($a | rtrimstr("\n") | tonumber)') || die "cannot compute the window of run $i"
    k6=$(k6_cpu "$work/out-$i/k6-cpu.stat" "$k6wall" "$(nproc)") || die "cannot read the k6 container CPU of run $i"
    stop_server
    (cd "$work" && load_line "scripts/load.sh $scenario data out-$i" "out-$i/$scenario.json" "$server" "$k6host" "$k6") >>"$work/runs.jsonl"
  done
  cpu_mark 1
  t1=$(x date -u +%Y-%m-%dT%H:%M:%SZ)
  x jq -n '$ENV | with_entries(select((.key | IN('"$KNOBS"')) and .value != "")) + {START: $start, INGEST_URL: $iu, API_URL: $au}' \
    --arg start "$load_start" --arg iu "http://127.0.0.1:$TUNNEL_INGEST" --arg au "http://127.0.0.1:$TUNNEL_API" >"$work/env.json"
  set_common
  x jq -s "$JQ_LIB$LOAD_RESULT" "${common[@]}" --arg scenario "$scenario" --argjson dstart "$load_start" \
    --slurpfile env "$work/env.json" --slurpfile probe "$work/probe.json" "$work/runs.jsonl" >"$work/result.json" || die "cannot aggregate the result"
}

[ "${1:-}" != check ] || { [ "$#" -eq 1 ] || usage; run_check; }
inv=$(printf '%q ' scripts/oracle2.sh "$@")
cmd=${1:-}
case $cmd in
  bench)
    [ "$#" -ge 3 ] || usage
    store=$2 scenario=$3
    shift 3
    case "$store $scenario" in
      "logs convert" | "metrics convert" | "traces convert" | "logs ingest" | "logs text-search" | "logs severity-counts" | "metrics ingest" | "metrics p95-by-service" | "metrics rate" | "metrics names" | "metrics compact" | "logs compact" | "traces ingest" | "traces search" | "traces lookup" | "traces compact") ;;
      *) usage ;;
    esac
    name=bench-$store-$scenario
    ;;
  load)
    [ "$#" -ge 2 ] || usage
    scenario=$2
    shift 2
    case $scenario in ingest | query | mixed) ;; *) usage ;; esac
    name=load-$scenario
    ;;
  *) usage ;;
esac
rev=HEAD size=day runs=5 mode='' out='' engine=''
while [ "$#" -gt 0 ]; do
  case $1 in --profile) profile=1; shift; continue ;; esac
  [ "$#" -ge 2 ] || usage
  case $1 in
    --mode) mode=$2 ;;
    --commit) rev=$2 ;;
    --size) size=$2 ;;
    --engine) engine=$2 ;;
    --runs) runs=$2 ;;
    --out) out=$2 ;;
    *) usage ;;
  esac
  shift 2
done
case $mode in cold | warm) ;; *) usage ;; esac
[ -z "$profile" ] || { [ "$cmd" = bench ] && [ "$scenario" != convert ]; } || usage
case "$cmd $size" in *" small" | *" day" | "bench 6h") ;; *) usage ;; esac
engine=${engine:-sqlite}
case $cmd:$engine:${store:-}:$scenario in
  load:sqlite:* | load:parquet:*) ;;
  load:* | bench:sqlite:*:compact | bench:parquet-merged:*:compact | bench:parquet-compacted:*:ingest | bench:parquet-compacted:*:compact) usage ;;
  bench:parquet*:*:convert) usage ;;
  bench:sqlite:* | bench:parquet*:logs:* | bench:parquet*:metrics:* | bench:parquet*:traces:*) ;;
  *) usage ;;
esac
[[ $runs =~ ^[1-9][0-9]*$ ]] || usage
settle_timeout=${ORACLE2_SETTLE_TIMEOUT:-300}
[[ $settle_timeout =~ ^[0-9]{1,9}$ ]] || die "ORACLE2_SETTLE_TIMEOUT must be a whole number of seconds, at most 9 digits" 2
settle_timeout=$((10#$settle_timeout))
sha=$(git rev-parse --verify --quiet "$rev^{commit}") || die "commit not found locally: fetch it first" 2
sha12=${sha:0:12}
runner=$(git rev-parse HEAD)
if [ "$cmd" = load ] && [ -n "$(git status --porcelain -- load scripts/load.sh)" ]; then
  die "load/ or scripts/load.sh has uncommitted changes: commit or stash them, the k6 instrument must be recorded" 2
fi
if [ -z "$out" ]; then
  out=$(result_stem "$sha12" "$name" "$engine" "$size" "$mode")
  if [ -n "$profile" ]; then out=$out-profile; else out=$out.json; fi
elif [[ $out != /* ]]; then
  out=$orig/$out
fi
targets=("$out")
if [ -n "$profile" ]; then targets=("$out.folded" "$out.txt"); release_wait=1000; fi
for f in "${targets[@]}"; do
  if [ -e "$f" ] || [ -L "$f" ]; then die "$f exists: delete it or pass --out" 2; fi
done

sweep
probe=0
"${SSH[@]}" "$HOST" "flock -n -E 75 $LOCK true" </dev/null || probe=$?
case $probe in
  0) ;;
  75) die "oracle2 is busy: a run holds the lock since $("${SSH[@]}" "$HOST" "cat $LOCK" </dev/null 2>/dev/null || echo unknown); measurements on oracle2 never overlap. Wait for it to finish." 3 ;;
  *) die "cannot reach oracle2" ;;
esac

work=$(mktemp -d -p "${TMPDIR:-/var/tmp}" tinyobserve-run.XXXXXX)
echo $$ >"$work/pid"
trap on_exit EXIT
trap 'exit 129' HUP
trap 'exit 130' INT TERM
trap : PIPE
mkdir "$work/src" "$work/remote"
git archive "$sha" | tar -x -C "$work/src"
rust_image=$(sed -n 's/^FROM \(rust:[^ ]*\) AS builder$/\1/p' "$work/src/Dockerfile")
[ "$(printf '%s\n' "$rust_image" | grep -c .)" -eq 1 ] || die "expected one rust builder image in the Dockerfile of $sha12"
packages=tinyobserve-dataset-gen
if [ "$cmd" = bench ]; then packages="$packages tinyobserve-storage-bench"; fi
log "building the dev tools from $sha12"
printf '%s\n' "$DEV_DOCKERFILE" | docker build --platform linux/amd64 -f - --build-arg "RUST_IMAGE=$rust_image" \
  --build-arg "PACKAGES=$packages" --output "type=local,dest=$work/bin" "$work/src" >&2
if [ "$cmd" = load ] || [ "$scenario" = convert ]; then
  log "building tinyobserve from $sha12"
  features=
  [ "$engine" = sqlite ] || features=parquet
  docker build --platform linux/amd64 --build-arg "FEATURES=$features" --output "type=local,dest=$work/release" "$work/src" >&2
fi
if [ "$cmd" = load ]; then
  load_start=$(($(date +%s) - 86400))
  "$work/bin/tinyobserve-dataset-gen" --out "$work/data" --size "$size" --start "$load_start" >&2
  ingest_token=$(od -An -N32 -tx1 /dev/urandom | tr -d ' \n')
  api_token=$(od -An -N32 -tx1 /dev/urandom | tr -d ' \n')
  (umask 077 && printf 'Authorization: Bearer %s\n' "$api_token" >"$work/api.header")
else
  "$work/bin/tinyobserve-dataset-gen" --out "$work/remote/data" --size "$size" >&2
  cp "$work/bin/tinyobserve-storage-bench" "$work/remote/"
  [ "$scenario" != convert ] || convert_input
fi

lock_start
if [ "$cmd" = load ]; then
  (umask 077 && load_config "$ingest_token" "$api_token" "$run/store" "$engine" "$work/src/crates/tinyobserve/src/config.rs" >"$work/remote/config.toml")
  x cp "$work/release/usr/bin/tinyobserve" "$work/remote/"
fi
log "copying to oracle2"
kill -0 "$lock_pid" || die "lock connection lost"
{ tar -C "$work/remote" -cf - . | "${SSH[@]}" "$HOST" "sh -c '$WRAP' wrap $run tar -xf - -C ."; } 7>&- &
child=$!
copy_status=0
wait "$child" || copy_status=$?
child=
[ "$copy_status" -eq 0 ] || die "copy failed"
if [ "$cmd" = bench ]; then run_bench; else run_load; fi
release finish
if [ "$verdict" != clean ]; then die "oracle2 was not reported clean (verdict: $verdict): no result published"; fi
if [ -n "$profile" ]; then
  publish "$work/profile.folded" "$out.folded" || die "cannot publish: $out.folded appeared meanwhile"
  publish "$work/profile.txt" "$out.txt" || die "cannot publish: $out.txt appeared meanwhile"
  echo "$out.folded"
  echo "$out.txt"
else
  publish "$work/result.json" "$out" || die "cannot publish: $out appeared meanwhile"
  echo "$out"
fi
echo "oracle2 clean"
