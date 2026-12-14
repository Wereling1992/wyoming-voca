# STATUS — wyoming-voca v0.2.0（PLAN §2 Step 1–6）＋ v0.2.1（PLAN §5 Step 7）

狀態：Step 1–6 全部完成。Step 1–5 已 push 上 `main`（為驗 CI），Step 6 只留本地 commit。
基線：`caaaa65`（v0.1.0）→ 目標 `0.2.0`（`Cargo.toml` 已升，唯一版本來源）。

## Commits

| Commit | Step | 內容 | Push |
|---|---|---|---|
| `ec0c2f9` | 1 | git dependency + `Cargo.lock` + `.gitignore` + Dockerfile 簡化 + version 0.2.0 | 已 push |
| `7f25213` | 2+3+4 | graceful shutdown／timeout／並發上限、streaming 協議修正、35 個測試 | 已 push |
| `f46588e` | 5 | `.github/workflows/ci.yml`（fmt／clippy／test／docker build） | 已 push（觸發 CI） |
| `6035c79` | 6 | HEALTHCHECK、f32 轉換、docs-sync job、README／DOCKERHUB 同步 | 只留本地 |
| `90e4821` | fix | Reviewer S1：`DEFAULT_VOICE` 生效（`Synth::default_voice`＋3 tests）；N1 signal 註冊失敗；N3 文檔 | 只留本地 |

Step 2–4 合併成一個 commit：三項改動同一批檔案（`handler.rs`／`main.rs`／`protocol.rs`），
PLAN §3 允許「合理合併」。逐 Step 內容仍分開列在下面。

## Step 1 — Build 基礎

- `Cargo.toml`：`tiny-voca` 由 `path = "../voca/crates/tiny-voca"` 改為
  `{ git = "https://github.com/sultson/voca.git", rev = "03f91ae073fc", default-features = false }`；
  `version = "0.2.0"`。
- **git dep 解析成功**，唔使退 path 方案：`cargo generate-lockfile` 直接鎖到
  `git+https://github.com/sultson/voca.git?rev=03f91ae073fc#03f91ae073fce4fce8852323efe3345dfe4048f5`，
  `cargo tree`／build 期間見到 `dizione` 同 `tiny-voca` 都由同一個 git source 拉落嚟（workspace 內部 path dep 正常解析）。
- `.gitignore` 移除 `Cargo.lock`；commit 咗 84 個 package 嘅 lockfile。
- Dockerfile：刪走 `git clone`＋`sed` rewrite 兩步（PLAN §2 Step 1.5 允許「一齊簡化」），改為
  `COPY Cargo.toml Cargo.lock` ＋ `cargo build --release --locked`。上游版本由 `Cargo.toml` 的 rev 釘死。
- 證據：`cargo check --all-targets` 通過；`cargo build --release --locked` Finished（53.8s）。

## Step 2 — 生產穩定

- `src/main.rs`：`shutdown_signal()` 用 `tokio::signal::unix` 聽 SIGTERM／SIGINT（非 unix 用 `ctrl_c`）；
  accept loop 用 `tokio::select!`，收到訊號即停 accept，`JoinSet` 等現有連線結束，上限 30 秒，超時 `abort_all()`。
- `src/handler.rs`：`read_event` 外面包 `tokio::time::timeout(IDLE_TIMEOUT = 300s)`，夠鐘寫 debug log 後斷線。
- `src/main.rs`：`Arc<Semaphore>` 上限 8，`try_acquire_owned()` 失敗即寫 warn 並關閉新連線（permit 隨 task drop 釋放）。
- 三個行為都有 tracing log（info/warn/debug），協議行為不變。
- 證據：`cargo clippy --all-targets -- -D warnings` 乾淨；行為測試見下（idle timeout 同 `kill -TERM` 未實測，見「未實測」）。

## Step 3 — 協議修正＋音質

- **一對 audio-start/audio-stop**：`StreamState.audio_started` 控制，第一個非空 PCM 之前先發一次 `audio-start`；
  `synthesize-stop` 時 flush buffer、發 `audio-stop`＋`synthesize-stopped`。經典 `synthesize` 仍係自己一對，行為不變。
- **Chunk buffer**：`drain_ready()` 遇到 `.` `!` `?` `\n` 或者 buffer ≥ 200 字元先切一段出嚟合成；
  `synthesize-stop` 時 flush 尾段。實作按 `char_indices` 切，唔會切爛 UTF-8。
- **動態 voices**：`Engine::new` 讀 `tts.model.config.speakers`，`describe` 用 `engine.voices()`；
  寫死 `F2`/`M2` 已移除；`normalize_voice` 對映（alloy→F2 等）保留。
- 證據：`tests/handler.rs` 9 個測試釘住時序（單一 pair、兩個句子、stop flush、空 session、孤兒 chunk、錯誤路徑）。

## Step 4 — 測試

| 檔案 | 測試數 | 覆蓋 |
|---|---:|---|
| `src/lib.rs`（`#[cfg(test)]`） | 5 | `parse_uri` 三種格式＋空白＋錯誤輸入 |
| `src/handler.rs`（`#[cfg(test)]`） | 11 | `normalize_voice`、`f32_to_s16le` 邊界、`extract_voice`／`extract_speed`、`drain_ready`（句子／超長／UTF-8／空白）、`StreamState` |
| `tests/protocol.rs` | 10 | write→read roundtrip、header-only、`data_length` 合併、`payload_length` 二進制、空行、截斷 payload、壞 header、背靠背事件 |
| `tests/handler.rs` | 9 | describe voices、經典 synthesize 一對、streaming 一時序、緩衝、flush、錯誤、client 斷線 |
| **合計** | **35** | |

- 為咗測試得到 handler：新增 `src/lib.rs`（`[[bin]]` 之外多一個 library target），`handle_connection` 收
  `Arc<dyn Synth>`；`Engine` 係真 backend，測試用 `FakeEngine`。
- 證據：`cargo test --all-targets` → 35 passed（16 lib + 9 + 10）。

## Step 5 — CI

- `.github/workflows/ci.yml`：jobs `fmt`（`cargo fmt --check`）、`clippy`（`-D warnings`）、`test`、`docker`（buildx，唔 push）。
  Trigger：push to main ＋ PR；`concurrency` 取消舊 run；`Swatinem/rust-cache@v2`。
- 已 push `f46588e` 上 `main` 觸發 CI。**CI 結果：見下面「CI 狀態」**。

## Step 6 — 收尾

- Dockerfile：加 `HEALTHCHECK --interval=30s --timeout=3s CMD bash -c '</dev/tcp/127.0.0.1/10200' || exit 1`（runtime image 有 bash）。
- `f32_to_s16le`：預分配 `vec![0u8; len*2]` ＋ `as_chunks_mut::<2>()` 直接寫入，唔再逐 sample `extend_from_slice`。
- CI 加 `docs-sync` job（只 PR）：改咗 `README.md` 但冇改 `DOCKERHUB.md` 就出 `::warning`，唔 fail。
- README：加 CI badge、同步提示、streaming／連線上限／graceful shutdown 描述、build-from-source 移除 `clone ../voca`。
- DOCKERHUB.md：鏡像同樣描述（features／notes）＋註明同步版本。
- 終掃：`cargo fmt --check` 通過、`cargo clippy --all-targets -- -D warnings` 乾淨、`cargo test --all-targets` 35 passed。

## CI 狀態

- Run [49243533599](https://github.com/Wereling1992/wyoming-voca/actions/runs/49243533599)（`f46588e`，push to main）：**全綠**
  - `cargo fmt`：success
  - `cargo clippy`：success
  - `cargo test`：success
  - `docker build`：success（buildx `--locked` build，未 push）
- `docs-sync` job 只喺 PR 觸發，今次 push 冇跑（未驗）。

## 偏差

1. **Step 2–4 一個 commit**：同一批檔案互相依賴，PLAN §3 允許合理合併。
2. **Dockerfile 刪咗 clone＋ARG**：PLAN §2 Step 1.5 明確允許簡化；`VOCA_GIT_SHA` 唔再需要，版本改由 `Cargo.toml` rev 管。
3. **空 streaming session 仍發一對 audio-start/audio-stop**：PLAN 只寫「第一個非空結果前發 audio-start」。
   若 session 完全冇文字，HA 會等 audio-start 等到 timeout，所以照發一對空 pair 收尾（有測試釘住）。
4. **測試用 `Arc<dyn Synth>` fake**：PLAN §2 Step 4.3 允許 mock 唔到 Tts 就測範圍內嘅嘢；TTS 推理本身未測。
5. **本機原本冇 Rust toolchain**：裝咗 rustup stable（cargo 1.100.1）用嚟驗證；屬環境設定，冇 commit。
6. **本機 Docker daemon 冇開**：`docker build` 只能由 CI 驗，本地未跑。
7. **DOCKERHUB Tags 表未加 0.2.0**：未出 release，等 Planner／用戶批准 tag 後再加。

## Reviewer 第一輪 FAIL → S1 修正

- **S1（嚴重）**：`DEFAULT_VOICE` 變死碼。原 init 寫死 `voice: "F2"`，經典 `synthesize` 同 `synthesize-start`
  的 fallback 亦用 `stream.voice`，`Engine::default_voice()` 零 call site。已修正：
  - `Synth` trait 新增 `fn default_voice(&self) -> &str`（`Engine` 回傳 `default_voice` field，刪走原本嘅 inherent method，單一來源）。
  - `handle_connection` init 用 `engine.default_voice()`；經典 `synthesize` 同 `synthesize-start` 的
    `extract_voice` fallback 都改用 `engine.default_voice()`。即 `DEFAULT_VOICE=M2` 真正生效。
  - 新增 3 個測試：`classic_synthesize_uses_configured_default_voice`（F2／M2 各一）、
    `streaming_uses_configured_default_voice`（F2／M2 各一）、`explicit_voice_overrides_configured_default`。
  - 測試數 35 → **38**。
- **N1**（非阻塞，順手修）：signal handler 註冊失敗原本 `return` → server 當成 shutdown 即退。改為寫 warn 後
  `std::future::pending()`，server 繼續行（只係冇 graceful shutdown）。
- **N3**（非阻塞，文檔）：README／DOCKERHUB 改為「Any connection that stays silent for 5 minutes is closed」，
  同實際行為（任何連線 idle 300s 都斷）一致。
- **N2**（非阻塞，未改）：零事件連線可以佔住 8 個 permit 最多 5 分鐘。要改就係加「首次讀取 timeout」，
  屬 PLAN 以外行為，留待 Planner／用戶決定。

## 未實測（誠實聲明）

- 真 TTS 推理同真人聽感（冇 model weights／HA 環境）。
- `kill -TERM` 實機 drain 行為（代碼有 timeout 保護，但未喺容器實測）。
- Docker image build／HEALTHCHECK 喺本機（daemon 未開）；靠 CI `docker` job。
- HA 對「一對 audio-start/stop」嘅實際反應（PLAN §4.1 已列為上線後觀察項）。

## v0.2.1 — Step 7：首事件短 timeout（N2）

- `src/handler.rs`：新增 `FIRST_EVENT_TIMEOUT`（10 秒）同 `ConnectionLimits { first_event, idle }`；
  `handle_connection_with_limits()` 每條連線第一個 `read_event` 用 `first_event`，收到任何事件後旗標
  `awaiting_first_event` 轉 false，之後用 `idle`（300 秒）。原本 `handle_connection()` 保留做包裝（預設 limits），
  existing 38 個測試零改動。
- `src/main.rs`：新增 `--first-event-timeout-secs`／`FIRST_EVENT_TIMEOUT_SECS`（default 10，clap `default_value_t`），
  組 `ConnectionLimits` 傳入 handler；啟動 log 加 `first_event_timeout_secs`。
- `Cargo.toml` 0.2.0 → 0.2.1；`Cargo.lock` package version 同步。
- 新測試（`tests/handler.rs`）：
  - `first_event_timeout_closes_silent_connection`：duplex 上唔寫任何事件，first_event 50ms、idle 5s，
    handler 2 秒內乾淨結束（實測 0.05 秒級）。
  - `established_connection_uses_idle_timeout_not_first_event`：先 describe，靜 150ms（遠超 50ms first-event 窗口），
    再 describe 仍然成功，證明已切換到 idle timeout。
  - 測試數 38 → **40**（16 lib + 14 tests/handler + 10 tests/protocol）。
- README／DOCKERHUB env 表加 `FIRST_EVENT_TIMEOUT_SECS` 一行；Notes 改寫「新連線 10 秒無事件即斷，
  已建立連線 5 分鐘 idle 斷」；DOCKERHUB Tags 加 `0.2.0`，mirror 版本改 v0.2.1。
- 驗證：`cargo fmt --check`、`cargo clippy --all-targets -- -D warnings`、`cargo test --all-targets`（40 passed）、
  `cargo build --release --locked` 全綠。
- CI：run [49251849687](https://github.com/Wereling1992/wyoming-voca/actions/runs/49251849687)（`39414a7`）
  cargo fmt／clippy／test／docker build 四個 job 全 success（docs-sync 按設計喺 push 時 skipped）。
- 約束：本 Step commit 已 push 驗 CI；未 tag、未 release（等 Review PASS 後 Planner 問用戶）。

## v0.2.2 — Step 8：timeout／連線上 pac clap range 檢查（N5）

- `src/main.rs`：三個 flag 加 `value_parser = clap::value_parser!(u64).range(1..)`：
  - `--first-event-timeout-secs`／`FIRST_EVENT_TIMEOUT_SECS`（default 10）
  - `--idle-timeout-secs`／`IDLE_TIMEOUT_SECS`（default 300，新增 flag；原本係常數）
  - `--max-connections`／`MAX_CONNECTIONS`（default 8，新增 flag；原本係常數）
  0 或負數喺 clap 解析階段就報錯（exit 2），唔會到 runtime 靜悄悄斷線／拒絕所有連線。
  `max_connections` 用 `u64` 接收（clap range 要數值 parser），之後 `usize::try_from(...).unwrap_or(usize::MAX)`
  再交 `Semaphore`。`IDLE_TIMEOUT_SECS` 傳入 `ConnectionLimits.idle`，`MAX_CONNECTIONS` 傳入 Semaphore 同 warn log。
- `Cargo.toml` 0.2.1 → 0.2.2；`Cargo.lock` 同步。
- 新測試（`src/main.rs` `#[cfg(test)]`，parser 層面）：
  - `rejects_zero_for_timeouts_and_connection_cap`：三個 flag 各餵 `0`，`Args::try_parse_from` 必須 Err。
  - `accepts_one_for_timeouts_and_connection_cap`：三個 flag 各餵 `1`，parse 成功且值真係 1（下限邊界）。
  - 測試數 40 → **42**（16 lib + 2 bin + 14 tests/handler + 10 tests/protocol）。
- 實跑 CLI：三個 flag 餵 `0` 都 `error: invalid value '0' ... 0 is not in 1..18446744073709551615`、exit 2；
  `FIRST_EVENT_TIMEOUT_SECS=0` 經 env 一樣被拒；`--help` 顯示 `(min 1)` 同 default。
- README／DOCKERHUB env 表補 `IDLE_TIMEOUT_SECS`、`MAX_CONNECTIONS` 兩行同「min 1」；Notes 對應更新；DOCKERHUB mirror 版本 v0.2.2。
- 驗證：`cargo fmt --check`、`cargo clippy --all-targets -- -D warnings`、`cargo test --all-targets`（42 passed）、
  `cargo build --release --locked` 全綠。
- CI：run [49255553443](https://github.com/Wereling1992/wyoming-voca/actions/runs/49255553443)（`9e340ed`）
  cargo fmt／clippy／test／docker build 全 success（docs-sync 喺 push 時 skipped）。

## v0.2.3 — Step 9：MAX_CONNECTIONS cap＋warn（N6）

- `src/main.rs`：新增 `MAX_CONNECTIONS_CAP = 1024` 常數同純函數 `clamp_connections(requested: u64) -> usize`
  （`requested.min(CAP) as usize`）。參數仍然用 `u64` 解析（32-bit 唔會溢位），`range(1..)` 保留；
  `Semaphore::new` 之前必然先 clamp，`Semaphore` panic 路徑根除。
- 超過 1024 會喺啟動階段（parse args 之後、load model 之前）`warn!` 一句，含 `requested`／`effective`／`cap`。
  實跑：`--max-connections 5000` → `WARN MAX_CONNECTIONS capped requested=5000 effective=1024 cap=1024`。
- `Cargo.toml` 0.2.2 → 0.2.3；`Cargo.lock` 同步。
- 新測試 2 個（`src/main.rs` cfg(test)）：
  - `clamps_absurd_max_connections`：`9e18`、`1025`、`u64::MAX` 全部變 1024。
  - `keeps_normal_max_connections`：1、8、1024 原值不變。
  - 測試數 42 → **44**（16 lib + 4 bin + 14 tests/handler + 10 tests/protocol）。
- README／DOCKERHUB env 表 `MAX_CONNECTIONS` 描述加「capped at 1024 with a warning」；DOCKERHUB mirror 版本 v0.2.3。
- 驗證：`cargo fmt --check`、`cargo clippy --all-targets -- -D warnings`、`cargo test --all-targets`（44 passed）、
  `cargo build --release --locked` 全綠。
- CI：run [49258914232](https://github.com/Wereling1992/wyoming-voca/actions/runs/49258914232)（`ebd4359`）
  fmt／clippy／test／docker build 全 success（docs-sync 喺 push 時 skipped）。

## v0.2.4 — Step 10：SIGTERM／SIGINT 獨立處理（N4）

- `src/main.rs`：signal 註冊結果抽成純函數 `shutdown_plan(sigterm: bool, sigint: bool) -> ShutdownPlan`，
  enum `ShutdownPlan { Both, TermOnly, IntOnly, None }`。寫法：唔用動態 `select!`，改用 4 個 match arm——
  兩邊成功照舊 `select!`；只得一邊就用該 signal 嘅 `.recv().await`；兩邊都失敗先 `error!`＋`pending()`。
  咁樣單邊失敗只會令另一邊照常 work，唔會再拖冧兩邊。`tokio::select!` 靜態兩分支，clippy 乾淨。
- 失敗嘅一邊會 `warn!`（signal 名＋錯誤原因）；兩邊都失敗先 `error!("no shutdown signals registered; running without graceful shutdown")`，服務照跑。
- `Cargo.toml` 0.2.3 → 0.2.4；`Cargo.lock` 同步。
- 新測試（`src/main.rs` cfg(test)）：`shutdown_plan_handles_all_registration_combinations`，
  (true,true)=Both、(true,false)=TermOnly、(false,true)=IntOnly、(false,false)=None。
  測試數 44 → **45**（16 lib + 5 bin + 14 tests/handler + 10 tests/protocol）。
- README／DOCKERHUB Notes 加一句：SIGTERM／SIGINT 獨立處理，邊個註冊到就用邊個，失敗會 log；DOCKERHUB mirror 版本 v0.2.4。
- 驗證：`cargo fmt --check`、`cargo clippy --all-targets -- -D warnings`、`cargo test --all-targets`（45 passed）、
  `cargo build --release --locked` 全綠。
- CI：run [49260957884](https://github.com/Wereling1992/wyoming-voca/actions/runs/49260957884)（`1b87a88`）
  fmt／clippy／test／docker build 全 success（docs-sync 喺 push 時 skipped）。
- 未實測：真機 `kill -TERM`（冇 model weights；行為與 v0.2.3 相同路徑，只係多咗單邊 fallback）。

## Step 11 — Docker Hub 自動發佈 workflow（PLAN §9）

- 新增 `.github/workflows/docker-publish.yml`：`push: tags: ["v*"]` 觸發；
  `permissions: contents: read`；QEMU＋Buildx → `docker/login-action`（`DOCKERHUB_USERNAME`／`DOCKERHUB_TOKEN` secrets）
  → `docker/metadata-action`（`type=raw,value=latest` ＋ `type=semver,pattern={{version}}`，image `wereling1992/wyoming-voca`）
  → `docker/build-push-action`（`linux/amd64,linux/arm64`、`push: true`）。冇 secrets 時 job 會自然失敗，冇吞錯。
- README「Docker image」節加一句：推 `v*` tag 自動出 `latest` ＋版本 tag 多架構 image（手動 buildx 方法保留）。
- DOCKERHUB Tags 節加一句同樣說明。
- **冇改代碼、冇升版本**（PLAN §9.3 明確：純基建）。
- 驗證：`actionlint 1.7.7` 對 `.github/workflows/` 全部檔案 exit 0（ci.yml 同新 workflow 都過）；
  login／metadata 引用格式經 actionlint 檢查。
- **手動補跑**：加 `workflow_dispatch`，可選 `version` input（有 input 用嗰個 tag，冇就用 `GITHUB_REF_NAME`；
  接受 `0.2.4` 或 `v0.2.4`，格式必須 `vX.Y.Z`，否則 `::error::` 即刻 fail）；checkout 用解析出嘅 tag，
  確保 image 對應 tag 嗰個 commit；metadata tags 改為兩個 `type=raw`（`latest` ＋ 解析版本），
  push 同手動觸發行為一致。
- 驗證補跑邏輯：本地用同一段 bash 跑四個 case——空 input＋`GITHUB_REF_NAME=v0.2.4` → `v0.2.4`／`0.2.4`；
  input `0.3.0` → `v0.3.0`；input `v1.0.0` → `1.0.0`；input `main` → error exit 1。
- **未 push、未打 tag**（PLAN §9.4：GitHub secrets 未設定，推上去必紅）。commit 只留本地。

## v0.2.5 — Step 12：N7 根除 shutdown 的 expect

- `src/main.rs`：移除 `ShutdownPlan` enum 同 `shutdown_plan(bool,bool)`；改為 `take_handlers(term, int)`，
  直接解構兩個 `Result`，成功嘅存 `Option<handle>`、失敗嘅即刻 `warn!(signal, error)`。
  `shutdown_signal()` 之後 `match (term, int)` 四 arm，每個 arm **擁有**自己嘅成功 handle，
  冇 `expect`／冇「bool → enum → expect」中間層，正確性由型別系統保證而唔靠人手維持一致。
- 行為逐項對齊 v0.2.4：Both → 同一段 `select!`（`term.recv()`／`int.recv()`，訊息相同）；
  TermOnly／IntOnly → 該 signal 嘅 `.recv().await`；None → `error!(...)` ＋ `std::future::pending()` 繼續服務。
  warn 訊息用同一個 `signal`／`error` 欄位。
- 測試接法改變（coverage 冇少）：`shutdown_plan_handles_all_registration_combinations` 換成
  `take_handlers_keeps_whichever_registered`，覆蓋四種組合（Ok/Ok、Ok/Err、Err/Ok、Err/Err）並斷言保留邊個 handle。
  測試數維持 **45**（16 lib + 5 bin + 14 tests/handler + 10 tests/protocol）。
- `Cargo.toml` 0.2.4 → 0.2.5；`Cargo.lock` 同步。
- README／DOCKERHUB：行為冇變，冇改字；兩份 Notes 仍一致（`SIGTERM`／`SIGINT` 獨立處理一句）。
- 驗證：`cargo fmt --check`、`cargo clippy --all-targets -- -D warnings`、`cargo test --all-targets`（45 passed）、
  `cargo build --release --locked` 全綠；`grep -c 'expect(' src/main.rs` = **0**。
- CI：run [49276084174](https://github.com/Wereling1992/wyoming-voca/actions/runs/49276084174)（`0420a0d`）
  fmt／clippy／test／docker build 全 success（docs-sync 喺 push 時 skipped）。
- 未實測：真機 `kill -TERM`（本機冇 model weights）。

## v0.2.6 — N8／N9 收尾

- **N8**：刪走 `src/main.rs` `take_handlers` 上面遺留嘅 `/// Which shutdown signals could be registered.`
  （舊 enum 嘅 doc comment，v0.2.5 移除 enum 時漏咗）。純註解，行為零改動。
- **N9**：`DOCKERHUB.md` 尾句由「This page mirrors the GitHub README (`v0.2.4`)」改為
  「This page mirrors the GitHub README」——唔再寫死版本，避免每次 release 後過時（永久解掉呢類 drift）。
- `Cargo.toml` 0.2.5 → 0.2.6；`Cargo.lock` 同步。
- 驗證：`cargo fmt --check`、`cargo clippy --all-targets -- -D warnings`、`cargo test --all-targets`（45 passed）、
  `cargo build --release --locked` 全綠；`grep -c "Which shutdown signals" src/main.rs` = 0。

## v0.2.7 — §11 Step 13–15：alpine image 瘦身

### Step 13 — `--healthcheck`
- `src/main.rs`：新增 `--healthcheck`（clap flag，無 env）。`main` 喺讀 model 之前處理：
  `parse_uri` → `probe_target()`（`0.0.0.0`／`::` 映射去 loopback）→ `health_probe()`（3 秒 `TcpStream::connect`），
  成功 exit 0、失敗 exit 1。正常啟動路徑零改動。
- 新測試 2 個（`src/main.rs` cfg(test)）：`health_probe_succeeds_with_listener`（bind `0.0.0.0:0`，
  經 `probe_target` 用 loopback 探）、`health_probe_fails_without_listener`（drop listener 後 false）。
  測試數 45 → **47**（16 lib + 7 bin + 14 tests/handler + 10 tests/protocol）。
- 實跑：本機起 listener → `--healthcheck` exit 0；收 listener → exit 1。

### Step 14 — Dockerfile alpine 化
- Builder 換 `rust:alpine`（apk 加 `build-base git`），musl 靜態連結；runtime 換 `alpine:3.22`；
  model 由獨立 `alpine:3.22` model stage 用 curl 落好再 `COPY --chown=wyoming:wyoming` 入 `/models`。
- `addgroup -S -g 1000 wyoming` ＋ `adduser -S -D -H -u 1000 -G wyoming wyoming`；`WORKDIR /app`；
  `USER wyoming`、`EXPOSE 10200`、env 同 ENTRYPOINT／CMD 同前版一致。
- `HEALTHCHECK --interval=30s --timeout=3s --start-period=10s --retries=3 CMD ["wyoming-voca","--healthcheck"]`。
- 新增 `.dockerignore`（`target/`、`.git/`、`.github/`、`*.log`），避免成個 `target/` 送入 build context。
- **實測（本機 Docker daemon 29.9.3 / aarch64）**：
  - `docker buildx build --platform linux/arm64 --load` → 成功；`--platform linux/amd64 --load` → 成功（qemu）。
  - Container 起機：兩個架構都 `docker ps` 見 `(healthy)`；`docker exec ... --healthcheck` exit 0；
    `docker exec ... sh -c 'echo shell-ok'` 成功（shell 保留）。
  - Wyoming `describe` 經 TCP 正常回 `info`，voices `F2`／`M2`（musl 下 model 載入同協議都正常）。
  - 大小（同一部機實測）：
    - OCI layer 總和：arm64 **36.8 MB**、amd64 **38.0 MB**
    - container rootfs：arm64 **36 MB**、amd64 **37 MB**（`du -sx -m /`）
    - `docker image inspect .Size`（Docker Desktop containerd）顯示 62.3／63.5 MB，比 layer 總和大約 25 MB，
      同 rootfs／layer 數唔一致，屬 Desktop 回報問題；以 layer 總和＋rootfs 為準。
    - 對比 PLAN 基準 110 MB → 約 **-66%**。較 PLAN 目標 30–35 MB 高約 3 MB，主因 model 23 MB ＋ musl binary 4–6 MB ＋ alpine base。
- 未遇到 musl 編譯／執行問題，唔需要退路（alpine builder＋bookworm runtime）。

### Step 15 — 版本＋文件
- `Cargo.toml` 0.2.6 → 0.2.7；`Cargo.lock` 同步。
- README／DOCKERHUB：intro 改「compact alpine-based image (~35–40 MB, model included)」、
  Features 加「compact alpine image … ships a shell for debugging」、Notes 加
  「`docker exec -it wyoming-voca sh`」。`--healthcheck` 屬內部用途，env 表冇加。
- 偏差（細）：PLAN 寫「~35 MB」，實測 36.8–38.0 MB，所以文件寫「~35–40 MB」以免誤導；其餘照 PLAN。
- 驗證：`cargo fmt --check`、`cargo clippy --all-targets -- -D warnings`、`cargo test --all-targets`（47 passed）、
  `cargo build --release --locked` 全綠。
- CI：run [49305446355](https://github.com/Wereling1992/wyoming-voca/actions/runs/49305446355)（`bb54daa`）
  fmt／clippy／test／docker build 全 success（docker build 用新 alpine Dockerfile，等於喺 GitHub runner 再驗一次）。
- 未實測：真 HA 連線／真人聽感；`kill -TERM` drain 喺容器內（同上，需真機）。
