#!/bin/bash
# rusttogether – Installation (läuft im Installer-Container als root).
# Lädt rusttogether selbst (GitHub Releases), yt-dlp, deno (JS-Runtime für yt-dlp) und ffmpeg.
# Wiederholbar ("Reinstall"): überschreibt das Programm und bin/, lässt data/, cache/ und logs/ in Ruhe.
set -euo pipefail

REPO=https://github.com/wildesPepega/rusttogether/releases
VERSION="${RUSTTOGETHER_VERSION:-latest}"

if [ "$(uname -m)" != "x86_64" ]; then
  echo "rusttogether gibt es fertig nur für x86_64. Dieser Node ist $(uname -m)." >&2
  exit 1
fi

apt-get update -qq
apt-get install -y -qq --no-install-recommends curl unzip xz-utils ca-certificates >/dev/null

mkdir -p /mnt/server/bin /mnt/server/data /mnt/server/cache
cd /mnt/server
TMP=$(mktemp -d)
trap 'rm -rf "$TMP"' EXIT

if [ "$VERSION" = "latest" ]; then
  URL="$REPO/latest/download/rusttogether-linux-x86_64"
else
  URL="$REPO/download/$VERSION/rusttogether-linux-x86_64"
fi
echo "Lade rusttogether ($VERSION) …"
curl -fsSL --retry 3 -o "$TMP/rusttogether" "$URL"
chmod 755 "$TMP/rusttogether"
mv -f "$TMP/rusttogether" rusttogether

echo "Lade yt-dlp …"
curl -fsSL --retry 3 -o "$TMP/yt-dlp" https://github.com/yt-dlp/yt-dlp/releases/latest/download/yt-dlp_linux
mv -f "$TMP/yt-dlp" bin/yt-dlp

echo "Lade deno …"
curl -fsSL --retry 3 -o "$TMP/deno.zip" https://github.com/denoland/deno/releases/latest/download/deno-x86_64-unknown-linux-gnu.zip
unzip -o -q "$TMP/deno.zip" -d "$TMP"
mv -f "$TMP/deno" bin/deno

echo "Lade ffmpeg …"
curl -fsSL --retry 3 -o "$TMP/ffmpeg.tar.xz" https://github.com/BtbN/FFmpeg-Builds/releases/download/latest/ffmpeg-master-latest-linux64-gpl.tar.xz
tar -xJf "$TMP/ffmpeg.tar.xz" -C "$TMP"
mv -f "$TMP"/ffmpeg-master-latest-linux64-gpl/bin/ffmpeg bin/ffmpeg
mv -f "$TMP"/ffmpeg-master-latest-linux64-gpl/bin/ffprobe bin/ffprobe

chmod +x bin/*

echo "Installation fertig: $(./rusttogether --version)"
echo "Server starten. Die Konsole zeigt dann den Link zur Einrichtung."
