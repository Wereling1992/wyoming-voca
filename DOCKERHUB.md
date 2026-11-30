# wyoming-voca

Wyoming Protocol TTS server powered by [sultson/voca](https://github.com/sultson/voca) (tiny-voca).

Extremely fast **English** offline speech · CPU-only · ~20 MB model · single Rust binary.

Use it with **Home Assistant** as a local TTS provider via the [Wyoming Protocol](https://www.home-assistant.io/integrations/wyoming/) integration.

---

## Quick start

```bash
docker run -d \
  --name wyoming-voca \
  -p 10200:10200 \
  --restart unless-stopped \
  wereling1992/wyoming-voca:latest
```

Then in Home Assistant:

1. **Settings → Devices & services → Add integration → Wyoming Protocol**
2. Host = IP of this container’s host · Port = `10200`
3. **Voice assistants → Text-to-speech** → program `voca`, voice `F2` or `M2`

---

## Features

- Wyoming TTS: classic `synthesize` + streaming (`synthesize-start` / `chunk` / `stop`)
- Voices: **F2** (female), **M2** (male) · American English
- Sample rate: 24 kHz · mono · 16-bit PCM
- Model baked into the image — no volume mount required
- No GPU

---

## Tags

| Tag | Meaning |
|-----|---------|
| `latest` | Current stable |
| `0.1.0` | Pinned release |

---

## Environment

| Variable | Default | Description |
|----------|---------|-------------|
| `WYOMING_URI` | `tcp://0.0.0.0:10200` | Listen address |
| `DEFAULT_VOICE` | `F2` | Default voice (`F2` or `M2`) |
| `VOCA_HOME` | `/models` | Model directory (usually leave as-is) |
| `RUST_LOG` | `info` | Log level (`debug`, `warn`, …) |

Example:

```bash
docker run -d \
  --name wyoming-voca \
  -p 10200:10200 \
  -e DEFAULT_VOICE=M2 \
  --restart unless-stopped \
  wereling1992/wyoming-voca:latest
```

---

## Compose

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

## Notes

- Trusted LAN only — Wyoming has no auth/encryption by design
- Architecture: build for the host you need (`linux/amd64` and/or `linux/arm64`)
- Upstream model: [sultson/voca](https://github.com/sultson/voca) · Apache-2.0

## Related

- OpenAI-compatible HTTP variant: [wereling1992/voca-server](https://hub.docker.com/r/wereling1992/voca-server)
