#!/usr/bin/env bash
# Runs a load scenario in Compose against tinyobserve capped to a Raspberry Pi 4B (ADR 0054).
# Every run starts from a fresh dataset and exits with k6's exit code. The store is empty, or with
# FULL_STORE=1 a copy of a cached week snapshot (ADR 0055, ADR 0056).
set -euo pipefail
unset CDPATH

SIGNALS=(metrics logs traces)
REUSE_SECONDS=21600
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

# The oldest day starts 7 days before the last UTC midnight at or before BUILT + REUSE + RUN,
# clamped to BUILT, so Retention (7 days) keeps it until the next midnight. The days overlap the
# scenario's day by at most REUSE + RUN (9 h 1 min with the default duration), a query run only.
snapshot_start() { # BUILT RUN
  local midnight=$((($1 + REUSE_SECONDS + $2) / 86400 * 86400))
  echo $(((midnight > $1 ? midnight : $1) - 604800))
}

# Conservative on nominal days, for both sizes: ingest and mixed refuse logs on the scenario's day (ADR 0056).
ends_by() { # SNAPSHOT_START RUN_START: the snapshot's 6 days end at or before RUN_START
  (($1 + 518400 <= $2))
}

# A cached snapshot that reaches the scenario's day is rebuilt when a new placement would not reach it.
choose() { # RC SCENARIO CACHED_START PLANNED_START RUN_START: reuse, build or refuse
  local rc=$1
  if [ "$2" != query ] && [ "$rc" = 0 ] && ! ends_by "$3" "$5"; then rc=1; fi
  if [ "$rc" = 0 ]; then echo reuse
  elif [ "$2" = query ] || ends_by "$4" "$5"; then echo build
  else echo refuse; fi
}

# The snapshot must end before the run does, so REUSE + RUN fits in one day. Ingest and mixed need
# a second to spare, or every placement clamps.
duration_ok() { # LENGTH [SCENARIO]
  local spare=0
  [ "${2:-query}" = query ] || spare=1
  (($(run_seconds "$1") + REUSE_SECONDS + spare <= 86400))
}

# Retention deletes the partition of START's day once the UTC day number passes it by 7.
outlives() { # NOW START POST: the oldest day file is still there at NOW + POST
  (($1 + $3 < ($2 / 86400 + 8) * 86400))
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
  ((built <= now && now - built < REUSE_SECONDS)) || return 1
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

check() {
  local failed=0 m=1797465600 run built start now meta i d length r planned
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
  declare -F run_length ends_by choose >/dev/null || { echo "check failed: run_length, ends_by or choose is missing" >&2; failed=1; }
  duration_ok 53999 ingest || { echo "check failed: 53999 s ingest duration rejected" >&2; failed=1; }
  ! duration_ok 54000 ingest || { echo "check failed: 54000 s ingest duration accepted" >&2; failed=1; }
  ! duration_ok 54000 mixed || { echo "check failed: 54000 s mixed duration accepted" >&2; failed=1; }
  duration_ok 54000 query || { echo "check failed: 54000 s query duration rejected" >&2; failed=1; }
  equal "run_length, query" "$(run_length query 60 10 30)" 60
  equal "run_length, mixed" "$(run_length mixed 300 10 30)" 300
  equal "run_length, ingest ignores DURATION_SECONDS" "$(run_length ingest x 10 30)" 300
  equal "run_length, ingest in base 10" "$(run_length ingest 1 08 09)" 72
  ! run_length ingest 60 0 30 >/dev/null || { echo "check failed: run_length accepted 0 steps" >&2; failed=1; }
  ! run_length ingest 60 10 x >/dev/null || { echo "check failed: run_length accepted a non-numeric step length" >&2; failed=1; }
  ! run_length mixed 1e3 10 30 >/dev/null || { echo "check failed: run_length accepted 1e3 s" >&2; failed=1; }

  start=$((m - 8 * 86400)) # Retention deletes its partition at M
  now=$((m - run))
  meta=$(meta_of $((now - 60)) "$start" day)
  expect stale "retention guard at the limit" "$meta" "$now"
  meta=$(meta_of $((now - 61)) "$start" day)
  expect fresh "retention guard one second earlier" "$meta" $((now - 1))
  meta=$(meta_of "$m" $((m - 604800)) day)
  expect fresh "retention guard, default run" "$meta" $((m + 60))
  expect stale "retention guard, run a day longer" "$meta" $((m + 60)) $((run + 86400))

  # Preparation that eats the allowance: fresh at the build, refused to start k6 an hour later.
  now=$((m - run - 901))
  meta=$(meta_of "$now" "$start" day)
  expect fresh "deadline, fresh at the build" "$meta" "$now"
  outlives $((now + 3600)) "$start" "$(post_seconds 60)" || { echo "check failed: deadline holds after 1 h" >&2; failed=1; }
  ! outlives $((now + 3601)) "$start" "$(post_seconds 60)" || { echo "check failed: deadline refused after 1 h and 1 s" >&2; failed=1; }

  built=$((m + 3600))
  equal "utc_day, midnight" "$(utc_day "$m")" 2026-12-17
  equal "utc_day, last second of the day before" "$(utc_day $((m - 1)))" 2026-12-16
  equal "start, early in the day" "$(snapshot_start "$built" "$run")" $((built - 604800))
  built=$((m + 86400 - REUSE_SECONDS - run - 1))
  equal "start, last second before the midnight window" "$(snapshot_start "$built" "$run")" $((built - 604800))
  built=$((m + 86400 - REUSE_SECONDS - run))
  equal "start, midnight inside the keep window" "$(snapshot_start "$built" "$run")" $((m + 86400 - 604800))
  built=$((m + 82800))
  equal "start, late in the day" "$(snapshot_start "$built" "$run")" $((m + 86400 - 604800))

  for i in $(seq 0 95); do
    built=$((m + i * 900)) start=$(snapshot_start "$built" "$run")
    expect fresh "reuse at the end of 6 h, build at +$((i * 900)) s" "$(meta_of "$built" "$start" day)" $((built + REUSE_SECONDS - 1))
  done

  # A 700 s ingest run, from its length to the placement and the choice at START = now - 1 day.
  length=$(run_length ingest 60 7 100)
  equal "wiring, ingest length" "$length" 700
  equal "wiring, run_seconds" "$(run_seconds "$length")" 11500
  equal "wiring, post_seconds" "$(post_seconds "$length")" 8800
  duration_ok "$length" ingest || { echo "check failed: 700 s ingest duration rejected" >&2; failed=1; }
  start=$(snapshot_start $((m + 3600)) "$(run_seconds "$length")")
  equal "wiring, start" "$start" $((m + 3600 - 604800))
  equal "wiring, early in the day" "$(choose 1 ingest "" "$start" $((m + 3600 - 86400)))" build
  start=$(snapshot_start $((m + 53300)) "$(run_seconds "$length")")
  equal "wiring, 700 s run late in the day" "$(choose 1 ingest "" "$start" $((m + 53300 - 86400)))" refuse

  built=$((m + 3600))
  ends_by "$(snapshot_start "$built" "$run")" $((built - 86400)) || { echo "check failed: ends_by, early build" >&2; failed=1; }
  built=$((m + 82800))
  ! ends_by "$(snapshot_start "$built" "$run")" $((built - 86400)) || { echo "check failed: ends_by, late build" >&2; failed=1; }
  ends_by "$m" $((m + 518400)) || { echo "check failed: ends_by, 6 days exactly" >&2; failed=1; }
  ! ends_by "$m" $((m + 518399)) || { echo "check failed: ends_by, one second short of 6 days" >&2; failed=1; }
  r=$(run_seconds 300)
  ends_by "$(snapshot_start $((m + 53699)) "$r")" $((m + 53699 - 86400)) || { echo "check failed: ends_by, 300 s build at +53699" >&2; failed=1; }
  ! ends_by "$(snapshot_start $((m + 53700)) "$r")" $((m + 53700 - 86400)) || { echo "check failed: ends_by, 300 s build at +53700" >&2; failed=1; }

  start=$(snapshot_start $((m + 3600)) "$(run_seconds 54000)")
  now=$((m + 3700))
  planned=$(snapshot_start "$now" "$r")
  equal "choose, cached reaches the day, planned does not" "$(choose 0 ingest "$start" "$planned" $((now - 86400)))" build
  equal "choose, query reuses the same snapshot" "$(choose 0 query "$start" "$planned" $((now - 86400)))" reuse
  equal "choose, mixed reuses an old snapshot" "$(choose 0 mixed $((now - 604800)) "$planned" $((now - 86400)))" reuse
  now=$((m + 82800))
  planned=$(snapshot_start "$now" "$r")
  equal "choose, late, cached reaches the day" "$(choose 0 ingest "$planned" "$planned" $((now - 86400)))" refuse
  equal "choose, late, no snapshot" "$(choose 1 ingest "" "$planned" $((now - 86400)))" refuse
  equal "choose, late, query builds" "$(choose 1 query "" "$planned" $((now - 86400)))" build

  [ "$failed" = 0 ] || exit 1
  echo "check passed"
}

usage() {
  echo "usage: scripts/load-stack.sh ingest|query|mixed OUT" >&2
  echo "       scripts/load-stack.sh check" >&2
  exit 2
}
if [ "$#" -eq 1 ] && [ "$1" = check ]; then
  check
  exit 0
fi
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
  duration_ok "$LENGTH" "$1" || usage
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
  SNAPSHOT_START=$(snapshot_start "$NOW" "$RUN")
  export COMMIT SIZE SNAPSHOT_BUILT SNAPSHOT_START
  meta=$(read_meta)
  rc=0
  fresh "$meta" "$COMMIT" "$SIZE" "$NOW" "$RUN" || rc=$?
  [ "$rc" != 2 ] || {
    echo "cannot compute or compare the snapshot inventory" >&2
    exit 1
  }
  cached=""
  if [ "$rc" = 0 ]; then cached=$(number "$meta" START); fi
  action=$(choose "$rc" "$1" "$cached" "$SNAPSHOT_START" "$START")
  if [ "$action" = reuse ]; then
    echo "reusing the snapshot built at $(number "$meta" BUILT)"
  elif [ "$action" = build ]; then
    echo "building the snapshot"
    docker volume rm "$VOLUME" >/dev/null
    docker volume create "$VOLUME" >/dev/null
    compose run --rm -T snapshot
    meta=$(read_meta)
    fresh "$meta" "$COMMIT" "$SIZE" "$(date +%s)" "$RUN" || {
      echo "the snapshot is incomplete, took 6 hours or more to build, or its oldest day file expires too soon" >&2
      exit 1
    }
  else
    echo "the snapshot would reach the $1 scenario's day until $(utc_day $((SNAPSHOT_START + 604800))) 00:00 UTC; rerun after that" >&2
    exit 1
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
