# wyoming-voca

Home Assistant 用嘅快速英文語音合成，完全喺你自己部機離線運行。佢講 Wyoming 協議，所以 Home Assistant 會當佢係一個本機 TTS provider。

[![CI](https://github.com/Wereling1992/wyoming-voca/actions/workflows/ci.yml/badge.svg)](https://github.com/Wereling1992/wyoming-voca/actions/workflows/ci.yml)
[![Docker Pulls](https://img.shields.io/docker/pulls/wereling1992/wyoming-voca)](https://hub.docker.com/r/wereling1992/wyoming-voca)
[![License](https://img.shields.io/github/license/Wereling1992/wyoming-voca.svg)](LICENSE)

- **數據源**：來自 [sultson/voca](https://github.com/sultson/voca)（tiny-voca 嘅 Rust 重寫版）嘅模型檔案，已經內建喺 image 入面
- **配合使用**：Home Assistant 內建嘅 [Wyoming Protocol](https://www.home-assistant.io/integrations/wyoming/) 整合，唔使 HACS

English documentation: [README.md](README.md).

## 功能

- **完全離線**：唔經雲端服務、唔使帳號；image pull 咗返嚟之後就喺你本機網絡運行。
- **只用 CPU**：唔需要 GPU。
- **兩把聲**：`F2`（女聲）同 `M2`（男聲），美式英語。
- **串流語音**：長回覆會快啲開始講，因為文字會先緩衝成句子，唔會逐個 chunk 斷開。
- **可調語調**：用 `SPEED`、`PITCH_SHIFT`、`PITCH_RANGE` 校快慢、音高同抑揚幅度。
- **細 image**：連模型大約 35–40 MB，唔使掛 volume。
- **內建健康檢查**：Docker 每 30 秒探一次 port，連續三次失敗就標記 container 為 unhealthy。
- **乾淨關機**：你停 container 嗰陣，已經講緊嘅音訊會播完（最多 30 秒）。
- **安全預設**：最多同時 8 個連線，靜默 client 會被斷開，唔會霸住個位。

## 安裝

### Docker（推薦）

1. 確認放 TTS server 嗰部機已經裝好 Docker 並且運行緊。
2. 啟動 container：

   ```bash
   docker run -d \
     --name wyoming-voca \
     -p 10200:10200 \
     --restart unless-stopped \
     wereling1992/wyoming-voca:latest
   ```

3. 開 Home Assistant，去 **設定 → 裝置與服務**。
4. 撳 **新增整合**，搜尋 **Wyoming Protocol**。
5. 輸入 Docker 主機嘅 LAN IP 同 port `10200`。
6. 去 **設定 → 語音助理 → 文字轉語音**，program 揀 `voca`，聲線揀 `F2` 或 `M2`。

### Docker Compose

repo 入面嘅 `docker-compose.yml` 係現成範例：

```yaml
services:
  wyoming-voca:
    image: wereling1992/wyoming-voca:latest
    container_name: wyoming-voca
    ports:
      - "10200:10200"
    environment:
      - DEFAULT_VOICE=F2
      # - SPEED=1.0          # 0.25–4.0，預設語速
      # - PITCH_SHIFT=0.0    # -12.0–12.0 半音，預設音高
      # - PITCH_RANGE=1.0    # 0.0–3.0，預設音高起伏
      - RUST_LOG=info
    restart: unless-stopped
```

用 `docker compose up -d` 起動，然後跟上面第 3–6 步加入 Home Assistant。

## 設定

所有設定都係環境變數，唔使配置文件。

| 變數 | 預設 | 說明 |
|---|---|---|
| `WYOMING_URI` | `tcp://0.0.0.0:10200` | 監聽地址 |
| `DEFAULT_VOICE` | `F2` | client 冇指定聲線時用邊把（`F2` 或 `M2`） |
| `SPEED` | `1.0` | 預設語速，`0.25`–`4.0`。0 或者負數喺啟動時會被拒收；大過 `4.0` 先 clamp 並 warn。client 有送就以 client 為準。 |
| `PITCH_SHIFT` | `0.0` | 預設音高，單位半音，`-12.0`–`12.0`。唔係數字喺啟動時會被拒收；超出 ±12 先 clamp 並 warn。client 有送就以 client 為準。 |
| `PITCH_RANGE` | `1.0` | 預設音高起伏（語調伸縮），`0.0`–`3.0`；`1.0` 保留模型原本語調，越細越平、越大越誇。負數或唔係數字喺啟動時會被拒收；大過 `3.0` 先 clamp 並 warn。 |
| `VOCA_HOME` | `/models` | 模型目錄；喺 Docker 入面保持原狀 |
| `FIRST_EVENT_TIMEOUT_SECS` | `10` | 新連線有幾多秒送第一個訊息（最少 1） |
| `IDLE_TIMEOUT_SECS` | `300` | 已建立嘅連線可以靜默幾多秒（最少 1） |
| `MAX_CONNECTIONS` | `8` | 同時允許幾多個連線（最少 1，上限 1024） |
| `RUST_LOG` | `info` | Log 級別（`trace`、`debug`、`info`、`warn`、`error`） |

用男聲做預設嘅例子：

```bash
docker run -d \
  --name wyoming-voca \
  -p 10200:10200 \
  -e DEFAULT_VOICE=M2 \
  --restart unless-stopped \
  wereling1992/wyoming-voca:latest
```

## 聲音同音訊

- **`F2`** 係女聲，**`M2`** 係男聲。`female`、`F`、`male`、`M` 同 OpenAI 風格嘅名（`alloy`、`nova`、`shimmer`、`echo`、`onyx`、`fable`）都會對應返呢兩把聲。
- **音訊格式**：24 kHz、單聲道、16-bit PCM。
- **語速**：可以逐個請求調整，限制喺 `0.25` 至 `4.0` 之間。
- **音高**：`PITCH_SHIFT` 可以將把聲升高或降低，最多一個八度；`PITCH_RANGE` 控制語調起伏幅度（`1.0` 係模型原本語調，`0.0` 平，`3.0` 誇）。呢兩個只可以由設定提供：Wyoming 協議冇音高欄位，所以 Home Assistant 冇得逐個請求送；語速就可以逐個請求送。
- **串流緩衝**：會喺 `.`、`!`、`?` 或者換行位切句；如果冇句尾，去到 200 個字都會切，令語調自然啲。

## 自動化範例

每朝 8 點報時（entity ID 要換返你自己嗰個）：

```yaml
automation:
  - alias: "早晨廣播"
    trigger:
      - platform: time
        at: "08:00:00"
    action:
      - service: tts.speak
        target:
          entity_id: tts.voca
        data:
          media_player_entity_id: media_player.living_room
          message: "早晨，而家係八點鐘。"
```

## 故障排除

- **Home Assistant 連唔到 server**：用 Docker 主機嘅 LAN IP，唔好用 `localhost`。喺 Home Assistant 入面，`localhost` 係指 Home Assistant 自己，唔係 Docker 主機。
- **文字轉語音入面冇 `voca` program**：reload 個 Wyoming 整合，再 reload 語音助理；重啟 Home Assistant 都得。
- **把聲唔啱或者被拒**：呢個模型淨係得 `F2` 同 `M2`，其他名會傳去模型然後失敗。
- **第一次用就連線斷**：新連線 10 秒內冇訊息就會被關；已建立但靜默嘅連線 5 分鐘後關。client 慢就調高 `FIRST_EVENT_TIMEOUT_SECS` 或 `IDLE_TIMEOUT_SECS`。
- **第 9 個 client 被拒**：預設上限 8 個同時連線，忙啲就調高 `MAX_CONNECTIONS`。
- **睇 log**：`docker logs -f wyoming-voca`；加 `-e RUST_LOG=debug` 睇細節。
- **睇 container 健康狀態**：`docker inspect --format '{{.State.Health.Status}}' wyoming-voca`。

## 由原始碼建置

上游 crate 係 pinned git dependency，Cargo 會自動 fetch。

```bash
# 模型權重
mkdir -p ~/.local/share/voca
curl -fsSL https://github.com/sultson/voca/releases/download/v0.1.0/voca-data.tar.gz \
  | tar -xz -C ~/.local/share/voca

cargo run --release -- --uri tcp://0.0.0.0:10200
```

自己 build Docker image：

```bash
docker build -t wereling1992/wyoming-voca:latest .
```

多架構 build：

```bash
docker buildx build --platform linux/amd64,linux/arm64 \
  -t wereling1992/wyoming-voca:latest --push .
```

## 開發

CI 每次 push 同 pull request 都會跑同一套檢查：

```bash
cargo fmt --all -- --check
cargo clippy --all-targets -- -D warnings
cargo test --all-targets
```

Image 會發佈 `linux/amd64` 同 `linux/arm64` 版本。Repo 仲有 `DOCKERHUB.md`（Docker Hub 上面用嘅副本）；如果 pull request 改咗 `README.md` 但冇改 `DOCKERHUB.md`，CI 會出 warning。

## 授權

Apache-2.0。見 [LICENSE](LICENSE) 同 [NOTICE](NOTICE)。

## 鳴謝

- [sultson/voca](https://github.com/sultson/voca)：Rust 重寫同模型檔案
- [n4ze3m/tiny-voca](https://github.com/n4ze3m/tiny-voca)：原始模型
- [OHF-Voice/wyoming](https://github.com/OHF-Voice/wyoming)：協議參考

相關：OpenAI 相容嘅 HTTP 版本喺 [Wereling1992/voca-server](https://github.com/Wereling1992/voca-server)。
