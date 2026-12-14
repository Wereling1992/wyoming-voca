# syntax=docker/dockerfile:1.7
# Multi-stage build → compact alpine runtime with the model baked in.
# Upstream tiny-voca is pinned in Cargo.toml (git dependency, rev = 03f91ae073fc).

# ---------------------------------------------------------------------------
# Stage 1: compile (alpine → musl, statically linked binary)
# ---------------------------------------------------------------------------
FROM rust:alpine AS builder

RUN apk add --no-cache build-base git

WORKDIR /src

COPY Cargo.toml Cargo.lock ./
COPY src ./src

RUN cargo build --release --locked \
    && strip target/release/wyoming-voca

# ---------------------------------------------------------------------------
# Stage 2: model data (~19 MB) fetched once, copied into the runtime image
# ---------------------------------------------------------------------------
FROM alpine:3.22 AS model

RUN apk add --no-cache curl

RUN mkdir -p /models \
    && curl -fsSL https://github.com/sultson/voca/releases/download/v0.1.0/voca-data.tar.gz \
       | tar -xz -C /models \
    && test -f /models/tiny-voca.safetensors \
    && test -d /models/phonemizer

# ---------------------------------------------------------------------------
# Stage 3: runtime (alpine keeps a shell for docker exec)
# ---------------------------------------------------------------------------
FROM alpine:3.22 AS runtime

RUN addgroup -S -g 1000 wyoming \
    && adduser -S -D -H -u 1000 -G wyoming wyoming

WORKDIR /app

COPY --from=builder /src/target/release/wyoming-voca /usr/local/bin/wyoming-voca
COPY --from=model --chown=wyoming:wyoming /models /models

USER wyoming
ENV VOCA_HOME=/models \
    WYOMING_URI=tcp://0.0.0.0:10200 \
    DEFAULT_VOICE=F2 \
    RUST_LOG=info

EXPOSE 10200
HEALTHCHECK --interval=30s --timeout=3s --start-period=10s --retries=3 \
    CMD ["wyoming-voca", "--healthcheck"]
ENTRYPOINT ["wyoming-voca"]
CMD ["--uri", "tcp://0.0.0.0:10200"]
