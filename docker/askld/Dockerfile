# ---- Build stage ----
ARG RUST_VERSION=1.89
FROM rust:${RUST_VERSION}-trixie AS builder

# System deps for building. libpq, which the binary links, comes with the
# base image.
RUN apt-get update && apt-get install -y --no-install-recommends \
    pkg-config \
 && rm -rf /var/lib/apt/lists/*

WORKDIR /src

# Copy the full workspace (simple & robust; rely on Docker layer cache)
COPY . .

# Build just the askld crate, with lockfile respected
RUN cargo build --locked --release -p askld

# ---- Runtime stage ----
FROM debian:trixie-slim AS runtime

# Minimal runtime deps: certs, tzdata, libpq (the binary links it) and nc
# (the entrypoint waits for Postgres with it).
# apt-get upgrade force-patches base packages (e.g. openssl/libssl3) to the
# latest trixie security releases even if the base image lags between rebuilds.
RUN apt-get update && apt-get upgrade -y && apt-get install -y --no-install-recommends \
    ca-certificates tzdata libpq5 netcat-openbsd \
 && rm -rf /var/lib/apt/lists/*

# Non-root user with uid 1000 to match your flake config
RUN useradd -u 1000 -m appuser

# Copy the compiled binary from the builder
COPY --from=builder /src/target/release/askld /usr/local/bin/askld

# Wait for Postgres when configured, then exec askld.
COPY docker/askld/askld-entrypoint.sh /usr/local/bin/askld-entrypoint
RUN chmod +x /usr/local/bin/askld-entrypoint

WORKDIR /app
EXPOSE 80
USER 1000

# The database comes from ASKL_DATABASE_URL (or a full command, as compose
# gives one); without it the server says so and exits.
ENTRYPOINT ["/usr/local/bin/askld-entrypoint"]
CMD ["serve","--host","0.0.0.0"]
