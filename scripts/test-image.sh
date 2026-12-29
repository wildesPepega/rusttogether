#!/usr/bin/env bash
# Starts a built image and checks that the server answers, finds its helper programs and stops cleanly.
# Usage: scripts/test-image.sh <image>
set -euo pipefail

IMAGE="$1"
ID=$(docker run -d -p 127.0.0.1::8080 "$IMAGE")
trap 'docker rm -f "$ID" >/dev/null' EXIT
URL="http://$(docker port "$ID" 8080/tcp | head -1)"

for _ in $(seq 90); do
  curl -fsS "$URL/healthz" >/dev/null 2>&1 && break
  [ "$(docker inspect -f '{{.State.Running}}' "$ID")" = true ] || break
  sleep 1
done
LOGS=$(docker logs "$ID" 2>&1)
echo "$LOGS"
curl -fsS "$URL/healthz"
echo
if grep -q "nicht gefunden" <<< "$LOGS"; then
  echo "A helper program is missing in the image." >&2
  exit 1
fi
docker exec "$ID" sh -c 'bin/yt-dlp --version && bin/deno --version && bin/ffmpeg -version | head -1'

docker stop -t 15 "$ID" >/dev/null
CODE=$(docker inspect -f '{{.State.ExitCode}}' "$ID")
if [ "$CODE" != 0 ]; then
  echo "The server exited with code $CODE after docker stop." >&2
  exit 1
fi
echo "Image OK"
