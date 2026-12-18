# syntax=docker/dockerfile:1

FROM node:22-bookworm-slim AS ui-builder
WORKDIR /src/apps/ui

COPY apps/ui/package.json apps/ui/package-lock.json ./
RUN npm ci

COPY apps/ui ./
RUN npm run build


FROM rust:1-bookworm AS rust-builder
RUN apt-get update && apt-get install -y --no-install-recommends \
    pkg-config \
    libssl-dev \
    libudev-dev \
    perl \
    make \
    cmake \
 && rm -rf /var/lib/apt/lists/*

WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY crates ./crates
COPY src-tauri ./src-tauri
COPY tools/bench ./tools/bench
COPY third_party/tao ./third_party/tao

RUN cargo build --release --locked -p aerotab-core --no-default-features --bin aerotab-web \
 && cargo build --release --locked -p aerotab-remote --no-default-features --features helper-bin --bin aerotab-remote-helper


FROM debian:bookworm-slim AS runtime
RUN apt-get update && apt-get install -y --no-install-recommends \
    ca-certificates \
    curl \
    libudev1 \
    openssl \
    tzdata \
 && rm -rf /var/lib/apt/lists/*

RUN groupadd --gid 10001 aerotab \
 && useradd --uid 10001 --gid 10001 --home-dir /data --shell /usr/sbin/nologin aerotab \
 && mkdir -p /data /app/ui/dist \
 && chown -R 10001:10001 /data /app

COPY --from=rust-builder /src/target/release/aerotab-web /usr/local/bin/aerotab-web
COPY --from=rust-builder /src/target/release/aerotab-remote-helper /usr/local/bin/aerotab-remote-helper
COPY --from=ui-builder /src/apps/ui/dist /app/ui/dist
COPY docker/entrypoint.sh /usr/local/bin/aerotab-entrypoint.sh
RUN chmod 0755 /usr/local/bin/aerotab-web /usr/local/bin/aerotab-remote-helper /usr/local/bin/aerotab-entrypoint.sh

USER 10001:10001
WORKDIR /app

ENV AEROTAB_DATA_DIR=/data \
    AEROTAB_WEB_UI_DIR=/app/ui/dist \
    AEROTAB_WEB_BIND=0.0.0.0:7443 \
    RUST_LOG=info

VOLUME ["/data"]
EXPOSE 7443

HEALTHCHECK --interval=30s --timeout=5s --start-period=15s --retries=3 \
  CMD curl -ksf https://127.0.0.1:7443/api/auth/status >/dev/null || exit 1

ENTRYPOINT ["/usr/local/bin/aerotab-entrypoint.sh"]
