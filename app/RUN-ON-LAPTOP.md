# TraceLab 0b.4 on Ubuntu

Use a local Ubuntu 24.04 desktop session with at least 1,536 × 900 available CSS pixels. Open Bash in the checked-out repository on `main`. Keep this terminal open between steps. The harness replays a recording as a proxy for live view. It does not capture a device.

## 1. Prepare the laptop

These commands install the [Tauri v2 Linux prerequisites](https://v2.tauri.app/start/prerequisites/), [Rust](https://rustup.rs/) and Node.js 24 LTS. Skip tools you already have. The pinned desktop dependencies require Rust 1.92 or newer. The headless crates still build on 1.88.

```bash
cd "$(git rev-parse --show-toplevel)"
sudo apt-get update
sudo apt-get install -y build-essential curl wget file git pkg-config python3 \
  libwebkit2gtk-4.1-dev libgtk-3-dev libjavascriptcoregtk-4.1-dev libsoup-3.0-dev \
  libxdo-dev libssl-dev libayatana-appindicator3-dev librsvg2-dev
if ! command -v rustup >/dev/null; then
  curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal
  source "$HOME/.cargo/env"
fi
rustup toolchain install stable --profile minimal
export RUSTUP_TOOLCHAIN=stable
export NVM_DIR="${NVM_DIR:-$HOME/.nvm}"
if [ ! -s "$NVM_DIR/nvm.sh" ]; then
  git clone --depth 1 --branch v0.40.3 https://github.com/nvm-sh/nvm.git "$NVM_DIR"
fi
source "$NVM_DIR/nvm.sh"
nvm install 24
nvm use 24
rustc --version
node --version
pkg-config --modversion webkit2gtk-4.1
test -n "$DISPLAY$WAYLAND_DISPLAY" && echo 'Desktop display detected'
```

## 2. Build and test

The app embeds the Vite output. Build the frontend before the Rust executable. No Tauri CLI or dev server is required.

```bash
export CARGO_TARGET_DIR="$PWD/target"
npm --prefix app ci &&
npm --prefix app test &&
npm --prefix app run build &&
cargo test --locked &&
cargo test --locked -p tracelab-bench &&
cargo build --locked --release -p tracelab-bench -p tracelab-app
```

## 3. Capture and replay

Close other workloads. Keep the laptop plugged in with a fixed power mode. This creates a fresh five-minute, 15-million-sample recording, checks it, then measures the core separately. The direct command prints its JSON path last. Keep that JSON beside the other evidence so the app can read the capture settings.

```bash
(
  set -eo pipefail
  git add Cargo.lock
  bin=target/release/tracelab-bench
  log=$("$bin" direct --seconds 300 --keep)
  printf '%s\n' "$log"
  report=$(printf '%s\n' "$log" | tail -n 1)
  recording=$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["recording"])' "$report")
  "$bin" query-window "$recording"
  target/release/tracelab-app "$recording"
)
```

1. Leave **1 plot** selected. Click **Start**. Keep the window visible and wait 60 seconds for the saved path.
2. Click **1 plot** to switch to **4 plots**, then click **Start** again. Wait for the second saved path and close the window.
3. **Stop** saves a partial run. Retain it, then repeat that plot count. Repeated runs use a numbered suffix.

Each animation callback offers a 10 s window advanced by 1/30 s of source time. Requests for all active plots run together. Busy ticks skip intermediate windows. Each chart is 1,500 CSS pixels wide and receives at most 3,000 points. The run records display settings and common WebKit, GTK and graphics environment overrides.

## 4. Read the results

```bash
python3 - <<'PY'
import json, pathlib, subprocess
rev = subprocess.check_output(["git", "rev-parse", "HEAD"], text=True).strip()[:12]
for plots in (1, 4):
    paths = sorted(pathlib.Path("evidence/0b").glob(f"chart-{plots}plot-{rev}*.json"))
    if not paths:
        print(plots, "plots missing")
    for path in paths:
        r = json.loads(path.read_text())
        print(path, r["reason"], "complete", r["complete"])
        print("fps", r["presented_fps"], "stalls", r["stalls"]["count"], "max ms", r["stalls"]["max_ms"])
        for stage, values in r["stages"].items():
            print(stage, values)
        print("all plots ms", r["all_plots_ms"])
PY
```

Compare four-plot throughput against **30 fps** and warm visible-window p95 against **100 ms**. A presented frame counts a fresh complete set of plots at the next animation callback. This estimates presentation opportunities. It cannot observe the physical display scanout. Stalls are callback gaps over 50 ms.

Per request, core time covers the indexed read and decimation. IPC is the round trip through decode minus core and decode time, so it includes Rust packing and scheduling. Draw measures synchronous uPlot canvas work. Visible time sums those four stages. Use `all_plots_ms` for elapsed time from dispatch through the last plot draw, since concurrent requests overlap. The headless command issues serial reads for comparison with 0b.3.
