#!/usr/bin/env bash
# The publish job's steps that need no secrets: check the tag against the Cargo version, check
# dist/, render release-notes.md and write dist/SHA256SUMS. Without a tag it uses the Cargo
# version, as the pull request dry run does.
set -euo pipefail

cd "$(dirname "$0")/.."
version="$(sed -n 's/^version = "\(.*\)"$/\1/p' Cargo.toml)"
tag="${1:-v$version}"
if [ -z "$version" ] || [ "$tag" != "v$version" ]; then
  echo "tag $tag does not match the Cargo version ${version:-unknown}" >&2
  exit 1
fi

shopt -s nullglob
amd64=(dist/tinyobserve_*_amd64.deb)
arm64=(dist/tinyobserve_*_arm64.deb)
if [ "${#amd64[@]}" -ne 1 ] || [ "${#arm64[@]}" -ne 1 ] \
  || [ ! -f dist/tinyobserve-x86_64-unknown-linux-musl ] \
  || [ ! -f dist/tinyobserve-aarch64-unknown-linux-musl ] \
  || [ "$(find dist -mindepth 1 | wc -l)" -ne 4 ]; then
  echo "dist/ must hold the two binaries and one .deb per architecture, and nothing else:" >&2
  find dist -mindepth 1 >&2
  exit 1
fi

git_cliff_version=2.14.2
tarball="git-cliff-${git_cliff_version}-x86_64-unknown-linux-gnu.tar.gz"
curl -fsSLO "https://github.com/orhun/git-cliff/releases/download/v${git_cliff_version}/$tarball"
echo "24f397c733add5390fdceee3a2088588ab0d5f944ce00d34cb7029b888cf2db4  $tarball" | sha256sum -c
tar -xzf "$tarball" --strip-components=1 "git-cliff-${git_cliff_version}/git-cliff"
# Commits since the previous tag, so an untagged pull request renders what its release would.
prev="$(git describe --tags --abbrev=0 HEAD^)"
./git-cliff --tag "$tag" --strip header --output release-notes.md "$prev..HEAD"
(cd dist && sha256sum tinyobserve* > SHA256SUMS)
