#!/bin/bash
# rusttogether – Installation der Hilfsprogramme (läuft im Installer-Container als root).
# Lädt yt-dlp, deno (JS-Runtime für yt-dlp) und ffmpeg nach /mnt/server/bin.
# Wiederholbar: überschreibt nur bin/, lässt data/, cache/ und das rusttogether-Binary in Ruhe.
set -euo pipefail

apt-get update -qq
apt-get install -y -qq --no-install-recommends curl unzip xz-utils ca-certificates >/dev/null

mkdir -p /mnt/server/bin /mnt/server/data /mnt/server/cache
cd /mnt/server
TMP=$(mktemp -d)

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
rm -rf "$TMP"

echo "Installation fertig."
echo "Nächster Schritt: die Datei 'rusttogether' per Dateimanager oder SFTP ins Hauptverzeichnis hochladen und den Server starten."
