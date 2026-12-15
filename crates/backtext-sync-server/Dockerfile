# syntax=docker/dockerfile:1
FROM rust:1-bookworm AS builder

RUN apt-get update \
    && apt-get install -y --no-install-recommends perl make pkg-config \
    && rm -rf /var/lib/apt/lists/*

WORKDIR /app
COPY Cargo.toml Cargo.lock ./
COPY crates ./crates
COPY src-tauri ./src-tauri

RUN cargo build --release --locked -p backtext-sync-server

FROM debian:bookworm-slim AS runtime

RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates \
    && rm -rf /var/lib/apt/lists/* \
    && useradd --system --uid 10001 --create-home --shell /usr/sbin/nologin backtext \
    && mkdir -p /data \
    && chown -R backtext:backtext /data

COPY --from=builder /app/target/release/backtext-sync-server /usr/local/bin/backtext-sync-server

USER backtext
VOLUME ["/data"]
ENV BACKTEXT_SYNC_BIND=0.0.0.0:8787 \
    BACKTEXT_SYNC_DATA_DIR=/data
EXPOSE 8787

CMD ["backtext-sync-server"]
