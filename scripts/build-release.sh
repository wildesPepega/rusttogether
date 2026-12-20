#!/usr/bin/env bash
# Baut das statische Linux-Binary (musl) und legt es mit dem Egg in dist/ ab.
set -euo pipefail
cd "$(dirname "$0")/.."

TARGET=x86_64-unknown-linux-musl
python3 -I egg/build-egg.py
cargo zigbuild --release --target "$TARGET"

mkdir -p dist
cp "target/$TARGET/release/rusttogether" dist/rusttogether
cp egg/egg-rusttogether.json dist/egg-rusttogether.json
file dist/rusttogether
ls -lh dist/
