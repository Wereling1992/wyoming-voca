# wyoming-voca

[![GitHub](https://img.shields.io/badge/GitHub-Wereling1992%2Fwyoming--voca-blue?logo=github)](https://github.com/Wereling1992/wyoming-voca)
[![Docker Pulls](https://img.shields.io/docker/pulls/wereling1992/wyoming-voca)](https://hub.docker.com/r/wereling1992/wyoming-voca)
[![License](https://img.shields.io/badge/License-Apache%202.0-blue.svg)](LICENSE)

Wyoming Protocol TTS server powered by [sultson/voca](https://github.com/sultson/voca) (Rust rewrite of [tiny-voca](https://github.com/n4ze3m/tiny-voca)).

Extremely fast **English** offline speech · CPU-only · ~20 MB model · single binary

Use with **Home Assistant** via the [Wyoming Protocol](https://www.home-assistant.io/integrations/wyoming/) integration.

- **Model**: tiny-voca (4.5 M parameters, two fixed voices)
- **Runtime**: pure Rust
- **Protocol**: Wyoming (TCP)
- **Port**: `10200`
- **Voices**: `F2` (female), `M2` (male)

**GitHub:** https://github.com/Wereling1992/wyoming-voca  
**Docker Hub:** [`wereling1992/wyoming-voca`](https://hub.docker.com/r/wereling1992/wyoming-voca)

Related: OpenAI-compatible HTTP server → [`voca-server`](https://github.com/Wereling1992/voca-server)

---

## Quick start

```bash
docker run -d \
  --name wyoming-voca \
  -p 10200:10200 \
  --restart unless-stopped \
  wereling1992/wyoming-voca:latest
```

Model is baked into the image. No volume needed.

### Home Assistant

1. **Settings → Devices & services → Add integration → Wyoming Protocol**
2. Host = IP of the machine running the container · Port = `10200`
3. **Voice assistants → Text-to-speech** → program `voca`, voice `F2` or `M2`

---

## Features

- Classic `synthesize`
- Streaming `synthesize-start` / `synthesize-chunk` / `synthesize-stop`
- 24 kHz mono 16-bit PCM
- No GPU

---

## Configuration

| Variable | Default | Description |
|----------|---------|-------------|
| `WYOMING_URI` | `tcp://0.0.0.0:10200` | Listen address |
| `DEFAULT_VOICE` | `F2` | Default voice (`F2` or `M2`) |
| `VOCA_HOME` | `/models` | Model directory (leave as-is in Docker) |
| `RUST_LOG` | `info` | Log level |

```bash
docker run -d \
  --name wyoming-voca \
  -p 10200:10200 \
  -e DEFAULT_VOICE=M2 \
  --restart unless-stopped \
  wereling1992/wyoming-voca:latest
```

### Compose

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

---

## Build from source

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
docker build -t wereling1992/wyoming-voca:0.1.0 \
             -t wereling1992/wyoming-voca:latest .
docker push wereling1992/wyoming-voca:0.1.0
docker push wereling1992/wyoming-voca:latest
```

Multi-arch (amd64 + arm64):

```bash
docker buildx build --platform linux/amd64,linux/arm64 \
  -t wereling1992/wyoming-voca:latest --push .
```

---

## Protocol notes

- Sample rate: **24000 Hz**, s16le, mono
- Voices advertised: `F2`, `M2` (`en_US`)
- `supports_synthesize_streaming: true`

Wyoming is intended for a trusted LAN (no auth / encryption by design).

---

## License

Apache-2.0 — see [LICENSE](LICENSE) and [NOTICE](NOTICE).

## Credits

- [sultson/voca](https://github.com/sultson/voca) — Rust rewrite
- [n4ze3m/tiny-voca](https://github.com/n4ze3m/tiny-voca) — original model
- [OHF-Voice/wyoming](https://github.com/OHF-Voice/wyoming) — protocol
