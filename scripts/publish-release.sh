#!/usr/bin/env bash
# Veröffentlicht ein GitHub-Release v<Version aus Cargo.toml> mit allen Paketen.
# Das Tag muss genau "v" + Cargo-Version sein: das Egg vergleicht es beim Start mit `rusttogether --version`.
# Vorher: Version in Cargo.toml erhöhen, committen und pushen.
set -euo pipefail
cd "$(dirname "$0")/.."

VERSION=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
TAG="v$VERSION"
if [ -n "$(git status --porcelain)" ]; then
  echo "Arbeitsverzeichnis nicht sauber. Erst committen." >&2
  exit 1
fi
git fetch -q origin main
if [ "$(git rev-parse HEAD)" != "$(git rev-parse origin/main)" ]; then
  echo "HEAD ist nicht origin/main. Erst pushen." >&2
  exit 1
fi

scripts/build-release.sh
test "$(dist/rusttogether --version)" = "rusttogether $VERSION"
# the self-update only installs a binary whose checksum matches
(cd dist && sha256sum rusttogether-linux-x86_64 > rusttogether-linux-x86_64.sha256)

gh release create "$TAG" --target "$(git rev-parse HEAD)" --title "rusttogether $TAG" --generate-notes --latest \
  dist/rusttogether-linux-x86_64 \
  dist/rusttogether-linux-x86_64.sha256 \
  rusttogether-linux-x86_64.tar.gz \
  rusttogether-pterodactyl.zip \
  dist/egg-rusttogether.json
echo "Veröffentlicht: $TAG"
