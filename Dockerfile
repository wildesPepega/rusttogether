# Packs the binary from scripts/build-release.sh (dist/rusttogether), the same one the GitHub release contains.
FROM debian:trixie-slim AS tools
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates curl unzip xz-utils
COPY scripts/install-tools.sh /
RUN /install-tools.sh /tools

FROM debian:trixie-slim
# tini reaps the child processes that yt-dlp leaves behind when a run is cancelled
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates tini && rm -rf /var/lib/apt/lists/*
RUN useradd --uid 1000 --home-dir /app --no-create-home rusttogether \
    && install -d -o 1000 -g 1000 /app /app/bin /app/data /app/cache /app/logs
# the user owns bin/ because yt-dlp replaces itself when it updates
COPY --from=tools --chown=1000:1000 /tools/bin/ /app/bin/
COPY --chmod=755 dist/rusttogether /app/rusttogether
COPY --chmod=755 docker/entrypoint.sh /entrypoint.sh
WORKDIR /app
USER 1000:1000
EXPOSE 8080
ENTRYPOINT ["tini", "--", "/entrypoint.sh"]
CMD ["serve"]
