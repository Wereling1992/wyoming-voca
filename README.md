# wyoming-voca

Fast English text to speech for Home Assistant, running fully offline on your own machine. It speaks the Wyoming protocol, so Home Assistant treats it as a local TTS provider.

[![CI](https://github.com/Wereling1992/wyoming-voca/actions/workflows/ci.yml/badge.svg)](https://github.com/Wereling1992/wyoming-voca/actions/workflows/ci.yml)
[![Docker Pulls](https://img.shields.io/docker/pulls/wereling1992/wyoming-voca)](https://hub.docker.com/r/wereling1992/wyoming-voca)
[![License](https://img.shields.io/github/license/Wereling1992/wyoming-voca.svg)](LICENSE)

- **Data source:** model files from [sultson/voca](https://github.com/sultson/voca) (a Rust rewrite of tiny-voca), baked into the image
- **Runs with:** Home Assistant's built-in [Wyoming Protocol](https://www.home-assistant.io/integrations/wyoming/) integration, no HACS needed

Documentation is also available in [繁體中文](README.zh-HK.md).

## Features

- **Fully offline**: no cloud service, no account; after the image is pulled it runs on your local network.
- **CPU only**: no GPU required.
- **Two voices**: `F2` (female) and `M2` (male), American English.
- **Streaming speech**: long replies start speaking sooner because text is buffered into sentences instead of one chunk at a time.
- **Tunable delivery**: `SPEED`, `PITCH_SHIFT`, and `PITCH_RANGE` set how fast, how high, and how expressive the default voice sounds.
- **Small image**: about 35–40 MB including the model, so no volume mount is needed.
- **Built-in health check**: Docker probes the port every 30 seconds and marks the container unhealthy after three failures.
- **Clean shutdown**: audio already being spoken finishes (up to 30 seconds) when you stop the container.
- **Safe defaults**: at most 8 connections at once, and silent clients are dropped instead of holding a slot.

## Installation

### Docker (Recommended)

1. Make sure Docker is installed and running on the machine that will host the TTS server.
2. Start the container:

   ```bash
   docker run -d \
     --name wyoming-voca \
     -p 10200:10200 \
     --restart unless-stopped \
     wereling1992/wyoming-voca:latest
   ```

3. Open Home Assistant and go to **Settings → Devices & Services**.
4. Click **Add Integration** and search for **Wyoming Protocol**.
5. Enter the LAN IP address of the Docker machine and port `10200`.
6. Go to **Settings → Voice Assistants → Text-to-Speech** and pick program `voca` with voice `F2` or `M2`.

### Docker Compose

`docker-compose.yml` in the repository is a ready-to-use example:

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
    # Optional: uncomment to tune delivery
    # - SPEED=1.0          # 0.25–4.0, default speech speed
    # - PITCH_SHIFT=0.0    # -12.0–12.0 semitones, default pitch shift
    # - PITCH_RANGE=1.0    # 0.0–3.0, default pitch range (intonation scaling)
    restart: unless-stopped
```

Run it with `docker compose up -d`, then follow steps 3–6 above to add it to Home Assistant.

## Configuration

All settings are environment variables, so no configuration file is needed.

| Variable | Default | Description |
|---|---|---|
| `WYOMING_URI` | `tcp://0.0.0.0:10200` | Listen address |
| `DEFAULT_VOICE` | `F2` | Voice used when the client asks for none (`F2` or `M2`) |
| `SPEED` | `1.0` | Default speech speed, `0.25`–`4.0`. Zero or a negative value is rejected at startup; a value above `4.0` is clamped with a warning. A speed the client sends wins. |
| `PITCH_SHIFT` | `0.0` | Default pitch shift in semitones, `-12.0`–`12.0`. A non-number is rejected at startup; a value beyond ±12 is clamped with a warning. A pitch the client sends wins. |
| `PITCH_RANGE` | `1.0` | Default pitch range (intonation scaling), `0.0`–`3.0`; `1.0` keeps the model's own intonation, lower is flatter, higher is more dramatic. A negative or non-numeric value is rejected at startup; a value above `3.0` is clamped with a warning. |
| `VOCA_HOME` | `/models` | Model directory; leave as-is in Docker |
| `FIRST_EVENT_TIMEOUT_SECS` | `10` | Seconds a new connection gets to send its first message (minimum 1) |
| `IDLE_TIMEOUT_SECS` | `300` | Seconds an established connection may stay silent (minimum 1) |
| `MAX_CONNECTIONS` | `8` | Concurrent connections allowed (minimum 1, capped at 1024) |
| `RUST_LOG` | `info` | Log level (`trace`, `debug`, `info`, `warn`, `error`) |

Example with the male voice as default:

```bash
docker run -d \
  --name wyoming-voca \
  -p 10200:10200 \
  -e DEFAULT_VOICE=M2 \
  --restart unless-stopped \
  wereling1992/wyoming-voca:latest
```

## Voices and Audio

- **`F2`** is the female voice and **`M2`** the male voice. Friendly aliases such as `female`, `F`, `male`, `M`, and OpenAI-style names (`alloy`, `nova`, `shimmer`, `echo`, `onyx`, `fable`) map to these two.
- **Audio format**: 24 kHz, mono, 16-bit PCM.
- **Speaking speed**: adjustable per request, clamped between `0.25` and `4.0`.
- **Pitch**: `PITCH_SHIFT` moves the voice up or down by up to one octave, and `PITCH_RANGE` scales intonation movement (`1.0` is the model's own intonation, `0.0` flat, `3.0` exaggerated). These two come from settings only: the Wyoming protocol carries no pitch field, so Home Assistant cannot send them per request, while speed can be sent per request.
- **Streaming buffer**: speech is cut at `.`, `!`, `?`, or a new line, and at 200 characters when no sentence end appears, so prosody stays natural.

## Automation Example

Announce the time every morning at 8:00 (replace the entity IDs with your own):

```yaml
automation:
  - alias: "Morning announcement"
    trigger:
      - platform: time
        at: "08:00:00"
    action:
      - service: tts.speak
        target:
          entity_id: tts.voca
        data:
          media_player_entity_id: media_player.living_room
          message: "Good morning. It is eight o'clock."
```

## Troubleshooting

- **Home Assistant cannot reach the server**: use the Docker host's LAN IP, not `localhost`. Inside Home Assistant, `localhost` means Home Assistant itself, not the container host.
- **No `voca` program in Text-to-Speech**: reload the Wyoming integration, then reload voice assistants. A Home Assistant restart also works.
- **The voice sounds wrong or is rejected**: only `F2` and `M2` exist in this model. Other names are passed to the model and fail.
- **Connection drops on first use**: a new connection that sends nothing within 10 seconds is closed; a silent established connection closes after 5 minutes. Raise `FIRST_EVENT_TIMEOUT_SECS` or `IDLE_TIMEOUT_SECS` if a client is slow.
- **The ninth client is refused**: the default limit is 8 concurrent connections. Raise `MAX_CONNECTIONS` for busier setups.
- **Check the logs**: `docker logs -f wyoming-voca`; add `-e RUST_LOG=debug` for detail.
- **Check container health**: `docker inspect --format '{{.State.Health.Status}}' wyoming-voca`.

## Building from Source

The upstream crate is a pinned git dependency, so Cargo fetches it automatically.

```bash
# Model weights
mkdir -p ~/.local/share/voca
curl -fsSL https://github.com/sultson/voca/releases/download/v0.1.0/voca-data.tar.gz \
  | tar -xz -C ~/.local/share/voca

cargo run --release -- --uri tcp://0.0.0.0:10200
```

Build the Docker image yourself:

```bash
docker build -t wereling1992/wyoming-voca:latest .
```

Multi-architecture build:

```bash
docker buildx build --platform linux/amd64,linux/arm64 \
  -t wereling1992/wyoming-voca:latest --push .
```

## Development

The same checks run in CI on every push and pull request:

```bash
cargo fmt --all -- --check
cargo clippy --all-targets -- -D warnings
cargo test --all-targets
```

Images are published for `linux/amd64` and `linux/arm64`. The repository also ships `DOCKERHUB.md`, the copy used on Docker Hub; CI warns on a pull request when `README.md` changes without `DOCKERHUB.md`.

## License

Apache-2.0. See [LICENSE](LICENSE) and [NOTICE](NOTICE).

## Credits

- [sultson/voca](https://github.com/sultson/voca): Rust rewrite and model data
- [n4ze3m/tiny-voca](https://github.com/n4ze3m/tiny-voca): original model
- [OHF-Voice/wyoming](https://github.com/OHF-Voice/wyoming): protocol reference

Related: an OpenAI-compatible HTTP variant lives at [Wereling1992/voca-server](https://github.com/Wereling1992/voca-server).
