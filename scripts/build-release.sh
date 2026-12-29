#!/usr/bin/env bash
# Baut das statische Linux-Binary (musl), legt es mit dem Egg in dist/ ab und erzeugt:
#   deploy/ + rusttogether-pterodactyl.zip     (Binary, Egg, Anleitung) für Pterodactyl
#   rusttogether-linux-x86_64.tar.gz           (Binary, .env.example, install-tools.sh, systemd-Unit, README) für Linux
set -euo pipefail
cd "$(dirname "$0")/.."

TARGET=x86_64-unknown-linux-musl
python3 -I egg/build-egg.py
cargo zigbuild --release --target "$TARGET"

mkdir -p dist
cp "target/$TARGET/release/rusttogether" dist/rusttogether
cp egg/egg-rusttogether.json dist/egg-rusttogether.json
file dist/rusttogether

rm -rf deploy rusttogether-pterodactyl.zip rusttogether-linux-x86_64.tar.gz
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

# natives Paket: ein Ordner rusttogether/ zum Entpacken, z. B. nach /opt
NATIVE=dist/native/rusttogether
rm -rf dist/native
mkdir -p "$NATIVE"
cp dist/rusttogether .env.example README.md scripts/install-tools.sh contrib/rusttogether.service "$NATIVE/"
chmod 755 "$NATIVE/rusttogether" "$NATIVE/install-tools.sh"
tar -C dist/native --owner=0 --group=0 -czf rusttogether-linux-x86_64.tar.gz rusttogether

# einzelnes Binary unter dem Namen, den das Egg von GitHub Releases lädt
cp dist/rusttogether dist/rusttogether-linux-x86_64
# the self-update only installs a binary whose checksum matches
(cd dist && sha256sum rusttogether-linux-x86_64 > rusttogether-linux-x86_64.sha256)

ls -lh deploy/ rusttogether-pterodactyl.zip rusttogether-linux-x86_64.tar.gz dist/rusttogether-linux-x86_64
