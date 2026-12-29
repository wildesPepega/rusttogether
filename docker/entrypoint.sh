#!/bin/sh
# YouTube breaks old yt-dlp versions within weeks, so the one in the image is updated at every start.
case "${1:-serve}" in
  serve | -*) timeout 60 bin/yt-dlp -U || echo "yt-dlp konnte nicht aktualisiert werden, nehme die vorhandene Version." ;;
esac
exec ./rusttogether "$@"
