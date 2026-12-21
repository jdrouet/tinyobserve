#!/bin/sh
# Builds the 6-day snapshot of a full-store query run through the storage adapter (ADR 0055).
# Runs in the snapshot service of load/compose.yaml; scripts/load-stack.sh validates the marker.
set -eu

: "${SNAPSHOT_START:?}" "${SNAPSHOT_BUILT:?}" "${COMMIT:?}" "${SIZE:?}"
SIGNALS="metrics logs traces"
began=$(date +%s)

# Each day has its own start and seed, so the days are distinct Batches (ADR 0016).
for s in $SIGNALS; do mkdir -p "/tmp/all/$s"; done
k=0
while [ "$k" -lt 6 ]; do
  tinyobserve-dataset-gen --out "/tmp/days/$k" --size "$SIZE" --seed $((k + 2)) \
    --start $((SNAPSHOT_START + k * 86400)) >/dev/null
  for s in $SIGNALS; do
    for f in "/tmp/days/$k/$s"/*.pb; do mv "$f" "/tmp/all/$s/$k-${f##*/}"; done
  done
  rm -rf "/tmp/days/$k"
  k=$((k + 1))
done

for s in $SIGNALS; do
  tinyobserve-storage-bench --store "$s" --scenario ingest --data /tmp/all --db "/snapshot/db-$s" \
    --commit "$COMMIT" --runs 1 >/dev/null &
  set -- "$@" $!
done
for pid; do wait "$pid"; done

mkdir /snapshot/store
for s in $SIGNALS; do
  mv "/snapshot/db-$s/run-1/$s" /snapshot/store/
  rm -rf "/snapshot/db-$s"
done

{
  echo "COMMIT=$COMMIT"
  echo "BUILT=$SNAPSHOT_BUILT"
  echo "START=$SNAPSHOT_START"
  echo "SIZE=$SIZE"
  echo "DAYS=6"
  for s in $SIGNALS; do echo "FILES $s $(find "/tmp/all/$s" -name '*.pb' | wc -l)"; done
  (cd /snapshot/store && for f in */*.sqlite; do echo "PART $f"; done)
} >/snapshot/meta.tmp
mv /snapshot/meta.tmp /snapshot/meta

echo "snapshot built in $(($(date +%s) - began)) s, store $(du -sh /snapshot/store | cut -f1), dataset scratch $(du -sh /tmp/all | cut -f1)"
