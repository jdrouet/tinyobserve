#!/usr/bin/env bash
# Runs a load scenario in Compose against tinyobserve capped to a Raspberry Pi 4B (ADR 0054).
# Every run starts from a fresh dataset and exits with k6's exit code. The store is empty, or with
# FULL_STORE=1 a copy of a cached week snapshot (ADR 0055, ADR 0056, ADR 0057). "suite OUT" runs the
# four standard runs and writes OUT/index.json.
set -euo pipefail
unset CDPATH

SIGNALS=(metrics logs traces)
REUSE_SECONDS=21600
# Logs and traces Retention in the load stack (ADR 0057).
RETENTION_DAYS=8
VOLUME=tinyobserve-load-snapshot

# k6's run after setup, with the defaults of load/scenarios.js passed in.
run_length() { # SCENARIO DURATION_SECONDS MAX_STEPS STEP_SECONDS
  if [ "$1" != ingest ]; then [[ $2 =~ ^[0-9]{1,9}$ ]] && echo $((10#$2))
  else [[ $3 =~ ^[0-9]{1,9}$ && $4 =~ ^[0-9]{1,9}$ ]] && ((10#$3 > 0 && 10#$4 > 0)) && echo $((10#$3 * 10#$4)); fi
}

# A run needs 2 h for k6's setup timeout and 1 h for the image build, copy, startup and teardown.
# The argument is the run length.
run_seconds() { echo $((3 * 3600 + 10#$1)); }
# After the copy: the setup timeout, the run length, then 15 min for teardown and the backstop.
post_seconds() { echo $((2 * 3600 + 10#$1 + 900)); }

utc_day() { # UNIX_TIME: its UTC date, with GNU date (-d @N) or BSD date (-r N)
  date -u -d "@$1" +%F 2>/dev/null || date -u -r "$1" +%F
}

per_day() { # SIZE SIGNAL: files in one day of the dataset
  case "$1/$2" in
    day/metrics) echo 2880 ;;
    day/logs | day/traces) echo 1440 ;;
    small/metrics) echo 30 ;;
    small/logs | small/traces) echo 15 ;;
    *) return 1 ;;
  esac
}

# The 6 days end at least a day before BUILT, so before any later START, and Retention keeps the oldest
# until after BUILT + 1 day. A whole minute keeps the first metrics Point, 1 s after START, on START's day.
snapshot_start() { # BUILT
  echo $((($1 - 604800) / 60 * 60))
}

# A reused snapshot must outlive the run, so REUSE + RUN fits in one day.
duration_ok() { # LENGTH
  (($(run_seconds "$1") + REUSE_SECONDS <= 86400))
}

# Retention deletes the partition of START's day once the UTC day number passes it by RETENTION_DAYS.
outlives() { # NOW START POST: the oldest day file is still there at NOW + POST
  (($1 + $3 < ($2 / 86400 + RETENTION_DAYS + 1) * 86400))
}

# Only the [telemetry] table counts: comments and blanks dropped, one active line per key.
retention_ok() { # CONFIG: logs and traces keep RETENTION_DAYS, metrics keep the default
  local t
  t=$(awk '/^[ \t]*\[/ { on = ($0 ~ /^[ \t]*\[telemetry\][ \t]*(#.*)?$/); next }
    on { sub(/#.*/, ""); gsub(/[ \t]/, ""); if ($0 != "") print }' <<<"$1")
  only "$t" logs_retention_days "logs_retention_days=$RETENTION_DAYS" &&
    only "$t" traces_retention_days "traces_retention_days=$RETENTION_DAYS" && ! grep -Eq '^["'\'']?metrics_retention_days["'\'']?=' <<<"$t"
}

parts() { # START: the partition files of a snapshot starting at START
  local s k d
  for s in "${SIGNALS[@]}"; do
    for k in 0 1 2 3 4 5; do
      d=$(utc_day "$(($1 + k * 86400))") || return 1
      echo "$s/$d.sqlite"
    done
  done
}

only() { # TEXT PREFIX LINE: exactly one line starts with PREFIX, and it is LINE
  [ "$(grep -c -- "^$2" <<<"$1")" = 1 ] && grep -Fxq -- "$3" <<<"$1"
}

number() { # TEXT KEY: the value of the single numeric KEY= line, in base 10
  local value
  [ "$(grep -c -- "^$2=" <<<"$1")" = 1 ] || return 1
  value=$(sed -n "s/^$2=//p" <<<"$1")
  [[ $value =~ ^[0-9]+$ ]] && echo $((10#$value))
}

# META is the marker, a line "---", then the partition files found in the snapshot volume.
# Returns 0 when fresh, 1 when stale, 2 when the inventory cannot be computed or compared.
fresh() { # META COMMIT SIZE NOW RUN
  local meta=$1 commit=$2 size=$3 now=$4 run=$5 marker listing built start s per line required in_marker on_disk
  marker=$(printf '%s\n' "$meta" | sed '/^---$/,$d')
  listing=$(printf '%s\n' "$meta" | sed '1,/^---$/d')
  only "$marker" COMMIT= "COMMIT=$commit" && only "$marker" SIZE= "SIZE=$size" || return 1
  only "$marker" DAYS= DAYS=6 || return 1
  built=$(number "$marker" BUILT) && start=$(number "$marker" START) || return 1
  ((built <= now && now - built < REUSE_SECONDS && start == $(snapshot_start "$built"))) || return 1
  outlives "$now" "$start" "$run" || return 1
  for s in "${SIGNALS[@]}"; do
    per=$(per_day "$size" "$s") || return 1
    only "$marker" "FILES $s " "FILES $s $((6 * per))" || return 1
  done
  required=$(parts "$start") || return 2
  in_marker=$(sed -n 's/^PART //p' <<<"$marker" | LC_ALL=C sort) || return 2
  on_disk=$(LC_ALL=C sort <<<"$listing") || return 2
  [ "$in_marker" = "$on_disk" ] || return 1
  while read -r line; do
    grep -Fxq -- "$line" <<<"$in_marker" || return 1
  done <<<"$required"
}

inventory() { # START: the partitions of 6 days of data, 7 dates unless START is a midnight
  local s o
  for s in "${SIGNALS[@]}"; do
    for o in 0 86400 172800 259200 345600 432000 518399; do utc_day "$(($1 + o))"; done | sort -u | sed "s|^|$s/|; s|\$|.sqlite|"
  done
}

meta_of() { # BUILT START SIZE: a valid marker and the matching partition listing
  local s
  echo "COMMIT=abc"
  echo "BUILT=$1"
  echo "START=$2"
  echo "SIZE=$3"
  echo "DAYS=6"
  for s in "${SIGNALS[@]}"; do echo "FILES $s $((6 * $(per_day "$3" "$s")))"; done
  inventory "$2" | sed 's/^/PART /'
  echo "---"
  inventory "$2"
}

run_one() { # NAME SCENARIO FULL OUT
  FULL_STORE=$3 "$SELF" "$2" "$4"
}

# Runs the four suite runs in order and writes OUT/index.json after each. Sets SUITE_FAILED and
# returns 0 so that errexit stays on for the file and index writes.
run_suite() { # OUT
  local name scenario full rc file runs='[]'
  SUITE_FAILED=0
  rm -f -- "$1/index.json" "$1/index.json.tmp"
  for name in ingest-empty ingest-full query-full mixed-full; do
    scenario=${name%-*}
    full=0
    if [ "${name#*-}" = full ]; then full=1; fi
    rm -f -- "$1/$scenario.json" "$1/$name.json"
    rc=0
    run_one "$name" "$scenario" "$full" "$1" || rc=$?
    file=""
    if [ -f "$1/$scenario.json" ]; then mv -- "$1/$scenario.json" "$1/$name.json"; fi
    if jq -se 'length == 1 and (.[0] | type == "object")' "$1/$name.json" >/dev/null 2>&1; then file=$name.json; fi
    if [ "$rc" != 0 ] || [ -z "$file" ]; then SUITE_FAILED=1; fi
    runs=$(jq -c --arg n "$name" --arg s "$scenario" --argjson f "$full" --arg file "$file" --argjson c "$rc" \
      '. + [{name: $n, scenario: $s, full_store: ($f == 1), file: (if $file == "" then null else $file end), exit_code: $c}]' <<<"$runs")
    jq -n --argjson runs "$runs" --arg commit "$COMMIT" --arg size "$SIZE" --arg cpus "$TINYOBSERVE_CPUS" --arg mem "$TINYOBSERVE_MEMORY" \
      --arg model "$CPU_MODEL" --arg cores "$CORES" --arg dcpus "$DOCKER_CPUS" --arg dmem "$DOCKER_MEMORY" \
      '{commit: $commit, size: $size, tinyobserve_cpus: $cpus, tinyobserve_memory: $mem, snapshot_days: 6,
        host: {cpu_model: (if $model == "" then null else $model end), cpus: ($cores | tonumber? // null)},
        docker: {cpus: ($dcpus | tonumber? // null), memory_bytes: ($dmem | tonumber? // null)}, runs: $runs}' >"$1/index.json.tmp"
    mv -- "$1/index.json.tmp" "$1/index.json"
  done
}

check() {
  local failed=0 m=1797465600 run built start now meta i d length r config good td modes calls ok f
  run=$(run_seconds 60)
  expect() { # WANT NAME META NOW [RUN] [COMMIT] [SIZE]
    local got=stale
    if fresh "$3" "${6:-abc}" "${7:-day}" "$4" "${5:-$run}"; then got=fresh; fi
    [ "$got" = "$1" ] || { echo "check failed: $2: want $1, got $got" >&2; failed=1; }
  }
  edit() { printf '%s\n' "$2" | sed "$1"; }
  equal() { [ "$2" = "$3" ] || { echo "check failed: $1: want $3, got $2" >&2; failed=1; }; }

  built=$((m + 3600)) start=$((built - 604800))
  meta=$(meta_of "$built" "$start" day)
  expect fresh "age 60" "$meta" $((built + 60))
  expect fresh "age just under 6 h" "$meta" $((built + 21599))
  expect stale "age 6 h" "$meta" $((built + 21600))
  expect stale "negative age" "$meta" $((built - 1))
  expect stale "other commit" "$meta" $((built + 60)) "$run" other day
  expect stale "other size, only SIZE differs" "$(edit 's/^SIZE=.*/SIZE=small/' "$meta")" $((built + 60))
  expect stale "empty meta" "" $((built + 60))
  expect stale "non-numeric BUILT" "$(edit 's/^BUILT=.*/BUILT=x/' "$meta")" $((built + 60))
  expect stale "DAYS missing" "$(grep -v '^DAYS=' <<<"$meta")" $((built + 60))
  expect stale "DAYS=x" "$(edit 's/^DAYS=.*/DAYS=x/' "$meta")" $((built + 60))
  expect stale "DAYS=5" "$(edit 's/^DAYS=.*/DAYS=5/' "$meta")" $((built + 60))
  expect stale "two DAYS lines" "$(edit 's/^DAYS=6$/DAYS=6\nDAYS=6/' "$meta")" $((built + 60))
  expect stale "FILES metrics short by a day" "$(edit 's/^FILES metrics .*/FILES metrics 14400/' "$meta")" $((built + 60))
  d=$(utc_day "$start")
  expect stale "PART traces missing" "$(grep -Fvx "PART traces/$d.sqlite" <<<"$meta")" $((built + 60))
  expect stale "PART present, file absent" "$(grep -Fvx "traces/$d.sqlite" <<<"$meta")" $((built + 60))
  d=$(utc_day "$((start + 518399))")
  [ "$d" != "$(utc_day "$((start + 432000))")" ] || { echo "check failed: fixture lacks a seventh date" >&2; failed=1; }
  expect stale "seventh PART present, file absent" "$(grep -Fvx "traces/$d.sqlite" <<<"$meta")" $((built + 60))
  expect stale "seventh file present, PART absent" "$(grep -Fvx "PART traces/$d.sqlite" <<<"$meta")" $((built + 60))
  expect stale "file on disk outside the inventory" "$meta
traces/1999-01-01.sqlite" $((built + 60))
  duration_ok 54000 || { echo "check failed: 54000 s duration rejected" >&2; failed=1; }
  ! duration_ok 54001 || { echo "check failed: 54001 s duration accepted" >&2; failed=1; }
  declare -F run_length retention_ok >/dev/null || { echo "check failed: run_length or retention_ok is missing" >&2; failed=1; }
  equal "run_length, query" "$(run_length query 60 10 30)" 60
  equal "run_length, mixed" "$(run_length mixed 300 10 30)" 300
  equal "run_length, ingest ignores DURATION_SECONDS" "$(run_length ingest x 10 30)" 300
  equal "run_length, ingest in base 10" "$(run_length ingest 1 08 09)" 72
  ! run_length ingest 60 0 30 >/dev/null || { echo "check failed: run_length accepted 0 steps" >&2; failed=1; }
  ! run_length ingest 60 10 x >/dev/null || { echo "check failed: run_length accepted a non-numeric step length" >&2; failed=1; }
  ! run_length mixed 1e3 10 30 >/dev/null || { echo "check failed: run_length accepted 1e3 s" >&2; failed=1; }

  start=$((m - 9 * 86400)) # Retention deletes its partition at M
  now=$((m - run))
  ! outlives "$now" "$start" "$run" || { echo "check failed: retention guard at the limit" >&2; failed=1; }
  outlives $((now - 1)) "$start" "$run" || { echo "check failed: retention guard one second earlier" >&2; failed=1; }
  meta=$(meta_of "$m" $((m - 604800)) day)
  expect fresh "retention guard, default run" "$meta" $((m + 60))
  expect stale "retention guard, run two days longer" "$meta" $((m + 60)) $((run + 172800))

  # Preparation that eats the allowance: fresh at the build, refused to start k6 an hour later.
  now=$((m - run - 901))
  outlives "$now" "$start" "$run" || { echo "check failed: deadline, outlives at the build" >&2; failed=1; }
  outlives $((now + 3600)) "$start" "$(post_seconds 60)" || { echo "check failed: deadline holds after 1 h" >&2; failed=1; }
  ! outlives $((now + 3601)) "$start" "$(post_seconds 60)" || { echo "check failed: deadline refused after 1 h and 1 s" >&2; failed=1; }

  equal "utc_day, midnight" "$(utc_day "$m")" 2026-12-17
  equal "utc_day, last second of the day before" "$(utc_day $((m - 1)))" 2026-12-16
  equal "start, exactly 7 days before the build" "$(snapshot_start "$m")" $((m - 604800))
  equal "start, late in the day" "$(snapshot_start $((m + 82800)))" $((m + 82800 - 604800))
  start=$(snapshot_start $((m + 86399)))
  equal "start, last second of the day, a whole minute" "$start" $((m + 86340 - 604800))
  equal "start, last second of the day, same UTC day as the first Point" "$(utc_day $((start + 1)))" "$(utc_day "$start")"
  equal "start, last second of the day, same UTC day as the unfloored start" "$(utc_day "$start")" "$(utc_day $((m + 86399 - 604800)))"

  # A snapshot placed for a build later in the day is stale, even when it was just built.
  built=$((m + 82800))
  expect stale "old placement, START at the next midnight" "$(meta_of "$built" $((m + 86400 - 604800)) day)" $((built + 60))
  expect fresh "placement 7 days before the build" "$(meta_of "$built" $((built - 604800)) day)" $((built + 60))

  # Any time of day: the 6 days end by START, and a reuse just under 6 h later outlives the
  # longest run.
  r=$(run_seconds 54000)
  for i in $(seq 0 900 85500) 53699 53700 86399; do
    built=$((m + i)) start=$(snapshot_start "$((m + i))")
    ((start + 518400 <= built - 86400)) || { echo "check failed: build at +$i s reaches START" >&2; failed=1; }
    expect fresh "reuse just under 6 h, build at +$i s" "$(meta_of "$built" "$start" day)" $((built + REUSE_SECONDS - 1)) "$r"
  done

  # A 700 s ingest run, from its length to the windows of the run.
  length=$(run_length ingest 60 7 100)
  equal "wiring, ingest length" "$length" 700
  equal "wiring, run_seconds" "$(run_seconds "$length")" 11500
  equal "wiring, post_seconds" "$(post_seconds "$length")" 8800
  duration_ok "$length" || { echo "check failed: 700 s ingest duration rejected" >&2; failed=1; }

  config=$(cat -- "$(dirname -- "$0")/../load/config.toml")
  retention_ok "$config" || { echo "check failed: load/config.toml must keep logs and traces Retention at $RETENTION_DAYS days and leave metrics at the default (ADR 0057)" >&2; failed=1; }
  good='[telemetry]
logs_retention_days = 8
traces_retention_days = 8'
  retention_ok "$good" || { echo "check failed: retention_ok rejected the minimal table" >&2; failed=1; }
  retention_ok '[storage]
data_dir = "x"

  [telemetry]   # keep
  logs_retention_days   =   8   # days
  traces_retention_days=8
  # metrics_retention_days = 30

[api]
logs_retention_days = 1' || { echo "check failed: retention_ok rejected an indented, commented table" >&2; failed=1; }
  ! retention_ok "$(edit 's/^logs_retention_days = 8/logs_retention_days = 7/' "$good")" || { echo "check failed: retention_ok accepted 7 days of logs" >&2; failed=1; }
  ! retention_ok "$(edit '/^traces_retention_days/d' "$good")" || { echo "check failed: retention_ok accepted a missing traces Retention" >&2; failed=1; }
  ! retention_ok "$good
metrics_retention_days = 8" || { echo "check failed: retention_ok accepted a metrics Retention" >&2; failed=1; }
  ! retention_ok "$(edit 's/^\[telemetry\]/[retention]/' "$good")" || { echo "check failed: retention_ok accepted keys outside [telemetry]" >&2; failed=1; }
  ! retention_ok "$(edit 's/^logs_retention_days = 8/logs_retention_days = "8"/' "$good")" || { echo "check failed: retention_ok accepted a quoted 8 for logs" >&2; failed=1; }
  ! retention_ok "$(edit 's/^traces_retention_days = 8/traces_retention_days = "8"/' "$good")" || { echo "check failed: retention_ok accepted a quoted 8 for traces" >&2; failed=1; }
  ! retention_ok "$good
\"metrics_retention_days\" = 1" || { echo "check failed: retention_ok accepted a double-quoted metrics key" >&2; failed=1; }
  ! retention_ok "$good
'metrics_retention_days' = 1" || { echo "check failed: retention_ok accepted a single-quoted metrics key" >&2; failed=1; }
  retention_ok "$good
metrics_retention_days_x = 1" || { echo "check failed: retention_ok rejected a longer key name" >&2; failed=1; }

  declare -F run_suite >/dev/null || { echo "check failed: run_suite is missing" >&2; exit 1; }
  td=$(mktemp -d)
  want() { # RUNS: the index of the fixture globals below
    jq -n -S -c --argjson r "$1" '{commit: "abc", size: "small", tinyobserve_cpus: "1.2", tinyobserve_memory: "4g", snapshot_days: 6,
      host: {cpu_model: "Test \"CPU\"", cpus: 8}, docker: {cpus: 4, memory_bytes: 1000}, runs: $r}'
  }
  wruns() { # "FILE CODE" for each run in order, FILE - for null
    printf '%s\n' "$@" | jq -R -s -c 'split("\n") as $l | [range(0; 4) as $i | ($l[$i] | split(" ")) as $v |
      {name: ["ingest-empty", "ingest-full", "query-full", "mixed-full"][$i], scenario: ["ingest", "ingest", "query", "mixed"][$i],
       full_store: ($i != 0), file: (if $v[0] == "-" then null else $v[0] end), exit_code: ($v[1] | tonumber)}]'
  }
  # A scenario's summary is ok, fail (exit 7), none (no file) or dup (two JSON objects).
  run_one() { # NAME SCENARIO FULL OUT
    local mode
    mode=$(tr ' ' '\n' <<<"$modes" | sed -n "s/^$1=//p")
    calls="${calls:+$calls }$1:$2:$3"
    if [ "$1" = ingest-empty ]; then
      if [ -e "$4/index.json" ]; then calls="$calls index=yes"; else calls="$calls index=no"; fi
    fi
    case "$mode" in
      ok) echo "{\"run\":\"$1\"}" >"$4/$2.json" ;;
      fail) echo "{\"run\":\"$1\"}" >"$4/$2.json"; return 7 ;;
      dup) echo '{}{}' >"$4/$2.json" ;;
    esac
  }
  suite_case() { # LABEL MODES RC "FILE CODE" x4
    local d="$td/$1" label=$1
    mkdir "$d"
    printf '{"stale":1}\n' | tee "$d/index.json" "$d/ingest.json" "$d/query.json" "$d/query-full.json" >/dev/null
    modes=$2 calls="" SUITE_FAILED=9
    shift 2
    COMMIT=abc SIZE=small TINYOBSERVE_CPUS=1.2 TINYOBSERVE_MEMORY=4g CPU_MODEL='Test "CPU"' CORES=8 DOCKER_CPUS=4 DOCKER_MEMORY=1000
    run_suite "$d"
    equal "suite $label, SUITE_FAILED" "$SUITE_FAILED" "$1"
    equal "suite $label, index" "$(jq -S -c . "$d/index.json")" "$(want "$(wruns "${@:2}")")"
    equal "suite $label, calls" "$calls" "ingest-empty:ingest:0 index=no ingest-full:ingest:1 query-full:query:1 mixed-full:mixed:1"
    for f in ingest query; do
      [ ! -e "$d/$f.json" ] || { echo "check failed: suite $label: $f.json was left behind" >&2; failed=1; }
    done
  }
  ok="ingest-empty=ok ingest-full=ok query-full=ok mixed-full=ok"
  suite_case "exit 0" "$ok" 0 "ingest-empty.json 0" "ingest-full.json 0" "query-full.json 0" "mixed-full.json 0"
  equal "suite exit 0, ingest-empty.json" "$(jq -r .run "$td/exit 0/ingest-empty.json")" ingest-empty
  equal "suite exit 0, ingest-full.json" "$(jq -r .run "$td/exit 0/ingest-full.json")" ingest-full
  suite_case "exit 7" "${ok/ingest-full=ok/ingest-full=fail}" 1 "ingest-empty.json 0" "ingest-full.json 7" "query-full.json 0" "mixed-full.json 0"
  equal "suite exit 7, summary kept" "$(jq -r .run "$td/exit 7/ingest-full.json")" ingest-full
  suite_case "no summary" "${ok/query-full=ok/query-full=none}" 1 "ingest-empty.json 0" "ingest-full.json 0" "- 0" "mixed-full.json 0"
  [ ! -e "$td/no summary/query-full.json" ] || { echo "check failed: suite no summary: stale query-full.json was kept" >&2; failed=1; }
  suite_case "invalid summary" "${ok/mixed-full=ok/mixed-full=dup}" 1 "ingest-empty.json 0" "ingest-full.json 0" "query-full.json 0" "- 0"
  rm -rf "$td"

  [ "$failed" = 0 ] || exit 1
  echo "check passed"
}

usage() {
  echo "usage: scripts/load-stack.sh ingest|query|mixed OUT" >&2
  echo "       scripts/load-stack.sh suite OUT" >&2
  echo "       scripts/load-stack.sh check" >&2
  exit 2
}

suite() { # OUT
  local out d
  SIZE=${SIZE:-day}
  case "$SIZE" in small | day) ;; *) usage ;; esac
  command -v jq >/dev/null || { echo "the suite needs jq" >&2; exit 1; }
  mkdir -p -- "$1"
  out="$(cd -P -- "$1/" && pwd -P)"
  SELF="$(cd -P -- "$(dirname -- "$0")" && pwd -P)/$(basename -- "$0")"
  COMMIT=$(git -C "$(dirname -- "$SELF")/.." rev-parse HEAD) || { echo "the suite needs a git checkout" >&2; exit 1; }
  TINYOBSERVE_CPUS=${TINYOBSERVE_CPUS:-1.2}
  TINYOBSERVE_MEMORY=${TINYOBSERVE_MEMORY:-4g}
  export SIZE TINYOBSERVE_CPUS TINYOBSERVE_MEMORY
  CPU_MODEL=$(sysctl -n machdep.cpu.brand_string 2>/dev/null) || CPU_MODEL=$(LC_ALL=C lscpu 2>/dev/null | sed -n 's/^Model name:[[:space:]]*//p' | sed -n 1p) || CPU_MODEL=""
  CORES=$(getconf _NPROCESSORS_ONLN 2>/dev/null) || CORES=$(sysctl -n hw.logicalcpu 2>/dev/null) || CORES=""
  if d=$(docker info --format '{{.NCPU}} {{.MemTotal}}' 2>/dev/null); then
    read -r DOCKER_CPUS DOCKER_MEMORY <<<"$d"
  else
    echo "docker is not available" >&2
    exit 1
  fi
  run_suite "$out"
  exit "$SUITE_FAILED"
}

if [ "$#" -eq 1 ] && [ "$1" = check ]; then
  check
  exit 0
fi
if [ "$#" -eq 2 ] && [ "$1" = suite ]; then suite "$2"; fi
[ "$#" -eq 2 ] || usage
case "$1" in ingest | query | mixed) ;; *) usage ;; esac
FULL=0
if [ "${FULL_STORE:-}" = 1 ]; then
  FULL=1
  # Compose reads the same variables, so export the validated values.
  if [ "$1" = mixed ]; then DURATION_SECONDS=${DURATION_SECONDS:-300}; else DURATION_SECONDS=${DURATION_SECONDS:-60}; fi
  MAX_STEPS=${MAX_STEPS:-10}
  STEP_SECONDS=${STEP_SECONDS:-30}
  LENGTH=$(run_length "$1" "$DURATION_SECONDS" "$MAX_STEPS" "$STEP_SECONDS") || usage
  duration_ok "$LENGTH" || usage
  export DURATION_SECONDS MAX_STEPS STEP_SECONDS
  case "${SIZE:-day}" in small | day) ;; *) usage ;; esac
  [ "$(utc_day 0 2>/dev/null)" = 1970-01-01 ] || {
    echo "FULL_STORE needs a date that prints a Unix time's date (GNU -d @N or BSD -r N)" >&2
    exit 1
  }
fi
mkdir -p -- "$2"
OUT="$(cd -P -- "$2/" && pwd -P)" # "/" keeps OUT=- from meaning OLDPWD
rm -f -- "$OUT/$1.json"
cd -P -- "$(dirname -- "$0")/.."

NOW=$(date +%s)
# A day dataset must start between now - 7 days and now - 23 hours (load/README.md).
START=$((NOW - 86400))
LOAD_USER="$(id -u):$(id -g)"
SNAPSHOT_DAYS=0
export SCENARIO="$1" OUT START LOAD_USER SNAPSHOT_DAYS
compose() { docker compose -f load/compose.yaml "$@"; }
# The marker, a line "---", then the partition files found in the snapshot volume.
read_meta() {
  compose run --build --rm -T snapshot sh -ec 'if [ -e /snapshot/meta ]; then cat /snapshot/meta; fi
echo ---
if [ -d /snapshot/store ]; then find /snapshot/store -mindepth 2 -maxdepth 2 -name "*.sqlite" -exec sh -c "for f; do echo \${f#/snapshot/store/}; done" sh {} +; fi'
}
docker volume create "$VOLUME" >/dev/null
trap 'compose down -v >/dev/null 2>&1 || true' EXIT
compose down -v >/dev/null 2>&1 || true

if [ "$FULL" = 1 ]; then
  RUN=$(run_seconds "$LENGTH")
  COMMIT=$(git rev-parse HEAD)
  SIZE=${SIZE:-day}
  SNAPSHOT_BUILT=$NOW
  SNAPSHOT_START=$(snapshot_start "$NOW")
  export COMMIT SIZE SNAPSHOT_BUILT SNAPSHOT_START
  meta=$(read_meta)
  rc=0
  fresh "$meta" "$COMMIT" "$SIZE" "$NOW" "$RUN" || rc=$?
  [ "$rc" != 2 ] || {
    echo "cannot compute or compare the snapshot inventory" >&2
    exit 1
  }
  if [ "$rc" = 0 ]; then
    echo "reusing the snapshot built at $(number "$meta" BUILT)"
  else
    echo "building the snapshot"
    docker volume rm "$VOLUME" >/dev/null
    docker volume create "$VOLUME" >/dev/null
    compose run --rm -T snapshot
    meta=$(read_meta)
    fresh "$meta" "$COMMIT" "$SIZE" "$(date +%s)" "$RUN" || {
      echo "the snapshot is incomplete, took 6 hours or more to build, or its oldest day file expires too soon" >&2
      exit 1
    }
  fi
  compose run --rm -T snapshot sh -ec 'listing=$(ls -A /var/lib/tinyobserve)
[ -z "$listing" ] || { echo "the data directory is not empty" >&2; exit 1; }
cp -a /snapshot/store/. /var/lib/tinyobserve/
chown -R 10001:10001 /var/lib/tinyobserve'
  if ! outlives "$(date +%s)" "$(number "$meta" START)" "$(post_seconds "$LENGTH")"; then
    echo "the snapshot's oldest day file would be deleted before the run ends; rerun to rebuild" >&2
    exit 1
  fi
  SNAPSHOT_DAYS=6
fi

status=0
compose run --build --rm k6 || status=$?

if [ "$FULL" = 1 ]; then
  expected=$(printf '%s\n' "$meta" | sed -n 's/^PART //p')
  present=$(compose run --rm -T snapshot sh -c 'find /var/lib/tinyobserve -mindepth 2 -maxdepth 2 -name "*.sqlite" -exec sh -c "for f; do echo \${f#/var/lib/tinyobserve/}; done" sh {} +')
  rc=0
  missing=$(printf '%s\n' "$expected" | grep -Fxv -f <(printf '%s\n' "$present")) || rc=$?
  [ "$rc" -le 1 ] || {
    echo "the day file comparison failed" >&2
    exit 1
  }
  if [ -n "$missing" ]; then
    echo "day files deleted during the run: $(echo "$missing" | tr '\n' ' ')" >&2
    exit 1
  fi
  echo "snapshot day files kept: $(printf '%s\n' "$expected" | wc -l)"
fi
exit "$status"
