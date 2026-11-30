# syntax=docker/dockerfile:1.7
# Multi-stage build → small runtime image with model baked in.
# Same pattern as wereling1992/voca-server.

# ---------------------------------------------------------------------------
# Stage 1: compile
# ---------------------------------------------------------------------------
FROM rust:bookworm AS builder

# Pin upstream for reproducible builds
ARG VOCA_GIT_SHA=03f91ae073fc

WORKDIR /src

RUN git clone https://github.com/sultson/voca.git /src/voca \
    && cd /src/voca \
    && git checkout "${VOCA_GIT_SHA}"

COPY Cargo.toml /src/wyoming-voca/Cargo.toml
COPY src /src/wyoming-voca/src

WORKDIR /src/wyoming-voca

RUN sed -i 's|path = "../voca/crates/tiny-voca"|path = "/src/voca/crates/tiny-voca"|' Cargo.toml \
    && cargo build --release \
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

COPY --from=builder /src/wyoming-voca/target/release/wyoming-voca /usr/local/bin/wyoming-voca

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
ENTRYPOINT ["wyoming-voca"]
CMD ["--uri", "tcp://0.0.0.0:10200"]
