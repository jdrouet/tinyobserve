#!/usr/bin/env bash
# Builds the web UI bundle in the pinned Node image into crates/telemetry-ui/build.
# Needs only Docker.
set -euo pipefail
unset CDPATH
cd -P -- "$(dirname -- "$0")/.."
dest=crates/telemetry-ui/build
rm -rf "$dest"
docker build --target ui-bundle --output "type=local,dest=$dest" .
# Docker may restore cached files with old mtimes, and cargo reruns the embed only for newer files.
find "$dest" -type f -exec touch {} +
for file in index.html first-load.txt; do
  if [ ! -f "$dest/$file" ]; then
    echo "ui-bundle: $dest/$file is missing after the build" >&2
    exit 1
  fi
done
