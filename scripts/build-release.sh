#!/usr/bin/env bash
# Baut das statische Linux-Binary (musl), legt es mit dem Egg in dist/ ab und
# erzeugt deploy/ (Binary, Egg, Anleitung) plus rusttogether-pterodactyl.zip daraus.
set -euo pipefail
cd "$(dirname "$0")/.."

TARGET=x86_64-unknown-linux-musl
python3 -I egg/build-egg.py
cargo zigbuild --release --target "$TARGET"

mkdir -p dist
cp "target/$TARGET/release/rusttogether" dist/rusttogether
cp egg/egg-rusttogether.json dist/egg-rusttogether.json
file dist/rusttogether

rm -rf deploy rusttogether-pterodactyl.zip
mkdir -p deploy
cp dist/rusttogether dist/egg-rusttogether.json egg/ANLEITUNG.txt deploy/
chmod 755 deploy/rusttogether
# flache ZIP (ohne Unterordner), damit "Entpacken" im Pterodactyl-Hauptverzeichnis alles an die richtige Stelle legt
python3 -I - deploy rusttogether-pterodactyl.zip <<'PY'
import os, sys, zipfile
src, out = sys.argv[1], sys.argv[2]
with zipfile.ZipFile(out, "w", zipfile.ZIP_DEFLATED, compresslevel=9) as z:
    for name in sorted(os.listdir(src)):
        path = os.path.join(src, name)
        info = zipfile.ZipInfo.from_file(path, arcname=name)
        info.compress_type = zipfile.ZIP_DEFLATED
        with open(path, "rb") as f:
            z.writestr(info, f.read())
PY
ls -lh deploy/ rusttogether-pterodactyl.zip
