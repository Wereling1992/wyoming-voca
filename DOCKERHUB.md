# wyoming-voca

Wyoming Protocol TTS server powered by [sultson/voca](https://github.com/sultson/voca) (tiny-voca).

Extremely fast **English** offline speech · CPU-only · compact alpine-based image (~35–40 MB, model included) · single Rust binary.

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
- Streaming sends **one** `audio-start`/`audio-stop` pair per session and buffers text into sentences, so prosody is not cut at every chunk
- Voices come from the model config (**F2** female, **M2** male) · American English
- Sample rate: 24 kHz · mono · 16-bit PCM
- Graceful shutdown on `SIGTERM`/`SIGINT` (in-flight audio drains, up to 30 s)
- Idle connections close after 5 minutes; at most 8 concurrent connections
- Model baked into the image — no volume mount required
- Compact alpine image (~35–40 MB) that still ships a shell for debugging
- No GPU

---

## Tags

| Tag | Meaning |
|-----|---------|
| `latest` | Current stable |
| `0.2.0` | Pinned release |
| `0.1.0` | Pinned release |

Tags are published automatically from git tags (`v*` → `latest` + version) through GitHub Actions; an older tag can be re-published with a manual workflow run.

---

## Environment

| Variable | Default | Description |
|----------|---------|-------------|
| `WYOMING_URI` | `tcp://0.0.0.0:10200` | Listen address |
| `DEFAULT_VOICE` | `F2` | Default voice (`F2` or `M2`) |
| `VOCA_HOME` | `/models` | Model directory (usually leave as-is) |
| `FIRST_EVENT_TIMEOUT_SECS` | `10` | Seconds a new connection gets to send its first event (min 1) |
| `IDLE_TIMEOUT_SECS` | `300` | Seconds an established connection may stay silent (min 1) |
| `MAX_CONNECTIONS` | `8` | Maximum concurrent connections (min 1, capped at 1024 with a warning) |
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
- English only · voices exposed by the model config · no voice cloning
- `SIGTERM` and `SIGINT` are handled independently: whichever registers triggers the graceful drain, and a failed registration is logged
- A new connection that sends nothing within 10 s is closed (adjust with `FIRST_EVENT_TIMEOUT_SECS`); established connections close after 5 idle minutes (`IDLE_TIMEOUT_SECS`); extra clients above `MAX_CONNECTIONS` are refused
- Architecture: build for the host you need (`linux/amd64` and/or `linux/arm64`)
- The runtime image keeps a shell: `docker exec -it wyoming-voca sh` to look around
- Upstream model: [sultson/voca](https://github.com/sultson/voca) · Apache-2.0
- This page mirrors the GitHub README

## Related

- OpenAI-compatible HTTP variant: [wereling1992/voca-server](https://hub.docker.com/r/wereling1992/voca-server)
