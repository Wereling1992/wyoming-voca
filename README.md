# wyoming-voca

[![GitHub](https://img.shields.io/badge/GitHub-Wereling1992%2Fwyoming--voca-blue?logo=github)](https://github.com/Wereling1992/wyoming-voca)
[![Docker Pulls](https://img.shields.io/docker/pulls/wereling1992/wyoming-voca)](https://hub.docker.com/r/wereling1992/wyoming-voca)
[![License](https://img.shields.io/badge/License-Apache%202.0-blue.svg)](LICENSE)

Wyoming Protocol TTS server powered by [sultson/voca](https://github.com/sultson/voca) (Rust rewrite of [tiny-voca](https://github.com/n4ze3m/tiny-voca)).

Extremely fast **English** offline speech · **CPU-only** · ~20 MB model · single Rust binary.

Use with **Home Assistant** via the [Wyoming Protocol](https://www.home-assistant.io/integrations/wyoming/) integration.

**Docker Hub:** [wereling1992/wyoming-voca](https://hub.docker.com/r/wereling1992/wyoming-voca)

Related: OpenAI-compatible HTTP variant → [voca-server](https://github.com/Wereling1992/voca-server)

## Features

- Wyoming TTS: classic `synthesize` + streaming (`synthesize-start` / `chunk` / `stop`)
- Voices: **F2** (female), **M2** (male) · American English
- Sample rate: 24 kHz · mono · 16-bit PCM
- Model baked into the image — no volume mount required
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
- English only · two fixed voices · no voice cloning
- Architecture: `linux/amd64` and/or `linux/arm64`

## Build from Source

```bash
# Upstream crate (path dependency)
git clone --depth 1 https://github.com/sultson/voca.git ../voca

# Model weights
mkdir -p ~/.local/share/voca
curl -fsSL https://github.com/sultson/voca/releases/download/v0.1.0/voca-data.tar.gz \
  | tar -xz -C ~/.local/share/voca

cargo run --release -- --uri tcp://0.0.0.0:10200
```

### Docker image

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
