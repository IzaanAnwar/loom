# loom hub: the team layer's server (`loom hub serve`), the same binary as on laptops. Generic for any container
# platform: no organisation, host or cluster names. Build from the repository root:
#   docker build -f deploy/Dockerfile -t loom-hub .
# The hub keeps its SQLite database on a volume at /data; sign-in settings come from flags and the
# LOOM_HUB_OIDC_SECRET environment variable (a secret, never baked in).

FROM node:22-bookworm-slim AS web
WORKDIR /src/web
RUN corepack enable
COPY web/package.json web/pnpm-lock.yaml ./
RUN pnpm install --frozen-lockfile
COPY web/ ./
RUN pnpm build

FROM rust:1.99-bookworm AS build
WORKDIR /src
COPY loom/ loom/
COPY templates/ templates/
COPY .claude-plugin/ .claude-plugin/
COPY hooks/ hooks/
COPY --from=web /src/web/dist web/dist
RUN cargo build --release --locked --manifest-path loom/Cargo.toml --bin loom

FROM debian:bookworm-slim
# curl: the hub reaches the sign-in provider through it (TLS from the system's CA store).
RUN apt-get update \
 && apt-get install -y --no-install-recommends ca-certificates curl \
 && rm -rf /var/lib/apt/lists/* \
 && useradd --system --uid 10001 --home-dir /data --shell /usr/sbin/nologin loom \
 && mkdir -p /data && chown loom /data
COPY --from=build /src/loom/target/release/loom /usr/local/bin/loom
USER 10001
VOLUME ["/data"]
EXPOSE 7979
HEALTHCHECK --interval=30s --timeout=5s CMD curl -fsS http://127.0.0.1:7979/healthz || exit 1
ENTRYPOINT ["loom", "hub", "serve", "--db", "/data/hub.db", "--bind", "0.0.0.0:7979"]
