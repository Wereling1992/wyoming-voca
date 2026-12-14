# wyoming-voca

[![CI](https://github.com/Wereling1992/wyoming-voca/actions/workflows/ci.yml/badge.svg)](https://github.com/Wereling1992/wyoming-voca/actions/workflows/ci.yml)
[![GitHub](https://img.shields.io/badge/GitHub-Wereling1992%2Fwyoming--voca-blue?logo=github)](https://github.com/Wereling1992/wyoming-voca)
[![Docker Pulls](https://img.shields.io/docker/pulls/wereling1992/wyoming-voca)](https://hub.docker.com/r/wereling1992/wyoming-voca)
[![License](https://img.shields.io/badge/License-Apache%202.0-blue.svg)](LICENSE)

Wyoming Protocol TTS server powered by [sultson/voca](https://github.com/sultson/voca) (Rust rewrite of [tiny-voca](https://github.com/n4ze3m/tiny-voca)).

Extremely fast **English** offline speech · **CPU-only** · compact alpine-based image (~35–40 MB, model included) · single Rust binary.

Use with **Home Assistant** via the [Wyoming Protocol](https://www.home-assistant.io/integrations/wyoming/) integration.

**Docker Hub:** [wereling1992/wyoming-voca](https://hub.docker.com/r/wereling1992/wyoming-voca)

Related: OpenAI-compatible HTTP variant → [voca-server](https://github.com/Wereling1992/voca-server)

> Updating this README? Mirror the change in [DOCKERHUB.md](DOCKERHUB.md) — CI warns when only one moves.

## Features

- Wyoming TTS: classic `synthesize` + streaming (`synthesize-start` / `chunk` / `stop`)
- Streaming sends **one** `audio-start`/`audio-stop` pair per session and buffers text into sentences, so prosody is not cut at every chunk
- Voices come from the model config (**F2** female, **M2** male) · American English
- Sample rate: 24 kHz · mono · 16-bit PCM
- Graceful shutdown on `SIGTERM`/`SIGINT` (in-flight audio drains, up to 30 s)
- Idle connections close after 5 minutes; at most 8 concurrent connections
- Model baked into the image — no volume mount required
- Compact alpine image (~35–40 MB) that still ships a shell for debugging
- **CPU-only** — no GPU required
- Fully offline after pull
- Pure Rust runtime

## Quick Start

### Docker (recommended)

```bash
docker run -d \
  --name wyoming-voca \
  -p 10200:10200 \
  --restart unless-stopped \
  wereling1992/wyoming-voca:latest
```

Model is baked into the image (~20 MB). No volume required.

### Home Assistant

1. **Settings → Devices & services → Add integration → Wyoming Protocol**
2. Host = IP of the machine running the container · Port = `10200`
3. **Voice assistants → Text-to-speech** → program `voca`, voice `F2` or `M2`

### Docker Compose

```yaml
services:
  wyoming-voca:
    image: wereling1992/wyoming-voca:latest
    container_name: wyoming-voca
    ports:
      - "10200:10200"
    environment:
      - DEFAULT_VOICE=F2
      - RUST_LOG=info
    restart: unless-stopped
```

## Environment Variables

| Variable      | Default             | Description                          |
|---------------|---------------------|--------------------------------------|
| WYOMING_URI   | tcp://0.0.0.0:10200 | Listen address                       |
| DEFAULT_VOICE | F2                  | Default voice (`F2` or `M2`)         |
| VOCA_HOME     | /models             | Model directory (leave as-is in Docker) |
| FIRST_EVENT_TIMEOUT_SECS | 10        | Seconds a new connection gets to send its first event (min 1) |
| IDLE_TIMEOUT_SECS | 300              | Seconds an established connection may stay silent (min 1) |
| MAX_CONNECTIONS | 8                 | Maximum concurrent connections (min 1, capped at 1024 with a warning) |
| RUST_LOG      | info                | Log level (`debug`, `warn`, …)       |

Example with male voice:

```bash
docker run -d \
  --name wyoming-voca \
  -p 10200:10200 \
  -e DEFAULT_VOICE=M2 \
  --restart unless-stopped \
  wereling1992/wyoming-voca:latest
```

## Notes

- Trusted LAN only — Wyoming has no auth/encryption by design
- English only · voices exposed by the model config · no voice cloning
- `SIGTERM` and `SIGINT` are handled independently: whichever registers triggers the graceful drain, and a failed registration is logged
- A new connection that sends nothing within 10 s is closed (adjust with `FIRST_EVENT_TIMEOUT_SECS`); established connections close after 5 idle minutes (`IDLE_TIMEOUT_SECS`); extra clients above `MAX_CONNECTIONS` are refused
- Architecture: `linux/amd64` and/or `linux/arm64`
- The runtime image keeps a shell: `docker exec -it wyoming-voca sh` to look around

## Build from Source

The upstream crate is a pinned git dependency (`rev = 03f91ae073fc`), so Cargo fetches it automatically.

```bash
# Model weights
mkdir -p ~/.local/share/voca
curl -fsSL https://github.com/sultson/voca/releases/download/v0.1.0/voca-data.tar.gz \
  | tar -xz -C ~/.local/share/voca

cargo run --release -- --uri tcp://0.0.0.0:10200
```

### Docker image

Pushing a `v*` git tag publishes `latest` plus the version tag for `linux/amd64` and `linux/arm64` automatically (GitHub Actions → Docker Hub). An existing tag can be re-published from the Actions tab with a manual *Docker publish* run (optional `version` input, e.g. `v0.2.4`).

Manual build:

```bash
docker build -t wereling1992/wyoming-voca:latest .
```

Multi-arch:

```bash
docker buildx build --platform linux/amd64,linux/arm64 \
  -t wereling1992/wyoming-voca:latest --push .
```

## License

Apache-2.0 — see [LICENSE](LICENSE) and [NOTICE](NOTICE).

## Credits

- [sultson/voca](https://github.com/sultson/voca) — Rust rewrite
- [n4ze3m/tiny-voca](https://github.com/n4ze3m/tiny-voca) — original model
- [OHF-Voice/wyoming](https://github.com/OHF-Voice/wyoming) — protocol
