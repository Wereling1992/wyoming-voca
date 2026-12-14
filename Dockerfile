# syntax=docker/dockerfile:1.7
# Multi-stage build → small runtime image with model baked in.
# Upstream tiny-voca is pinned in Cargo.toml (git dependency, rev = 03f91ae073fc).

# ---------------------------------------------------------------------------
# Stage 1: compile
# ---------------------------------------------------------------------------
FROM rust:bookworm AS builder

WORKDIR /src

COPY Cargo.toml Cargo.lock ./
COPY src ./src

RUN cargo build --release --locked \
    && strip target/release/wyoming-voca

# ---------------------------------------------------------------------------
# Stage 2: runtime
# ---------------------------------------------------------------------------
FROM debian:bookworm-slim AS runtime

RUN apt-get update && apt-get install -y --no-install-recommends \
        ca-certificates curl \
    && rm -rf /var/lib/apt/lists/* \
    && useradd -r -u 1000 -m -d /home/wyoming wyoming

WORKDIR /app

COPY --from=builder /src/target/release/wyoming-voca /usr/local/bin/wyoming-voca

# Model data (~19 MB) — baked into image
RUN mkdir -p /models \
    && curl -fsSL https://github.com/sultson/voca/releases/download/v0.1.0/voca-data.tar.gz \
       | tar -xz -C /models \
    && chown -R wyoming:wyoming /models \
    && test -f /models/tiny-voca.safetensors \
    && test -d /models/phonemizer

USER wyoming
ENV VOCA_HOME=/models \
    WYOMING_URI=tcp://0.0.0.0:10200 \
    DEFAULT_VOICE=F2 \
    RUST_LOG=info

EXPOSE 10200
HEALTHCHECK --interval=30s --timeout=3s CMD bash -c '</dev/tcp/127.0.0.1/10200' || exit 1
ENTRYPOINT ["wyoming-voca"]
CMD ["--uri", "tcp://0.0.0.0:10200"]
