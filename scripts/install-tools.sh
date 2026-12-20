#!/usr/bin/env bash
# Downloads the helper programs rusttogether needs into <dir>/bin (default: the current directory):
#   yt-dlp  (fetches the videos), deno (JavaScript runtime for yt-dlp), ffmpeg + ffprobe (downloads, probing)
# Run it again to update them. Needs curl, unzip and tar with xz support. No root needed.
# Usage: scripts/install-tools.sh [dir]
set -euo pipefail

DIR="${1:-.}"
for tool in curl unzip tar; do
  command -v "$tool" >/dev/null || { echo "Bitte zuerst $tool installieren." >&2; exit 1; }
done

case "$(uname -m)" in
  x86_64 | amd64)
    YTDLP=yt-dlp_linux
    DENO=deno-x86_64-unknown-linux-gnu.zip
    FFMPEG=ffmpeg-master-latest-linux64-gpl
    ;;
  aarch64 | arm64)
    YTDLP=yt-dlp_linux_aarch64
    DENO=deno-aarch64-unknown-linux-gnu.zip
    FFMPEG=ffmpeg-master-latest-linuxarm64-gpl
    ;;
  *)
    echo "Nicht unterstützte Architektur: $(uname -m)" >&2
    exit 1
    ;;
esac

mkdir -p "$DIR/bin"
TMP=$(mktemp -d)
trap 'rm -rf "$TMP"' EXIT

echo "Lade yt-dlp …"
curl -fsSL --retry 3 -o "$TMP/yt-dlp" "https://github.com/yt-dlp/yt-dlp/releases/latest/download/$YTDLP"
install -m 755 "$TMP/yt-dlp" "$DIR/bin/yt-dlp"

echo "Lade deno …"
curl -fsSL --retry 3 -o "$TMP/deno.zip" "https://github.com/denoland/deno/releases/latest/download/$DENO"
unzip -o -q "$TMP/deno.zip" -d "$TMP"
install -m 755 "$TMP/deno" "$DIR/bin/deno"

echo "Lade ffmpeg …"
curl -fsSL --retry 3 -o "$TMP/ffmpeg.tar.xz" "https://github.com/BtbN/FFmpeg-Builds/releases/download/latest/$FFMPEG.tar.xz"
tar -xJf "$TMP/ffmpeg.tar.xz" -C "$TMP"
install -m 755 "$TMP/$FFMPEG/bin/ffmpeg" "$DIR/bin/ffmpeg"
install -m 755 "$TMP/$FFMPEG/bin/ffprobe" "$DIR/bin/ffprobe"

echo "Fertig: $(cd "$DIR/bin" && pwd)"
