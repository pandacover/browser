# Measuring navigation and interaction on Windows

On pull requests, the Windows Build job uploads `performance-windows-x64` with logs and JSON for four workloads. It checks fixture behavior and completion without imposing a hardware-dependent timing threshold. The release workflow on main skips these workloads.

Run the native Windows build with Node.js 22 or newer from a non-elevated terminal. WebView2 ignores debugging arguments from the environment in elevated processes. On GitHub-hosted Windows runners the harness sets a temporary WebView2 policy for the test executable and removes it on exit. The harness creates a temporary profile for each mode and deletes it after closing its own browser. Leave the window visible. Avoid interacting with it during a run.

```powershell
node tests/performance-benchmark.mjs .\dist\portable\browser.exe --runs=5 --out=performance.json
```

To compare a previous build with the current build, use `--modes=control` on the earlier executable and `--modes=control,saver` on the current one. Run both on the same device, on the same power plan, with the same WebView2 runtime and the same number of repetitions. Repeat the comparison in reverse order to check for temperature and background load effects.

To check each media and filtering control independently, plus the exact-host exception, run this short test.

```powershell
node tests/performance-benchmark.mjs .\dist\portable\browser.exe --runs=1 --scenarios=normal --modes=control,ads,trackers,autoplay,media,saver,exception
```

To isolate local search, use the history workload. It seeds a separate temporary profile with 10,000 visits and 200 bookmarks and opens the native command bar.

```powershell
node tests/performance-benchmark.mjs .\dist\portable\browser.exe --history --runs=100 --out=history.json
```

Each repetition sends a new query, adds one character, removes it, then repeats the shorter query. The test checks that the returned URLs match and that identical queries return the same ranking. Measurements cover the command bar's round trip through the host, including IPC and lookup. They exclude input debounce, rendering and external search. The first five repetitions warm up the browser. This workload runs with default settings and skips the navigation scenarios.

The agent workload uses the Windows release test executable, a loopback article and a scripted model provider. It times the call from issuing `read_page` to receiving the screened result. The article's image takes 1.2 seconds to respond. The benchmark checks that both modes return the end of the article and that only progressive reads return before the image finishes.

```powershell
$env:BROWSER_READ_ONLY = "1"
$env:BROWSER_AGENT_RELEASE = "1"
$env:BROWSER_READ_BENCH = "7"
$env:BROWSER_READ_OUTPUT = "agent-reads.json"
node tests/agent-e2e.mjs
```

## Workload

The test drives the real sidebar, tab views and network filters over the Chrome DevTools Protocol. It serves a synthetic search results page on loopback. A local HTTP proxy serves two simulated third-party assets under ad and analytics hostnames. It never forwards a request. WebView2 receives loopback resolver rules for this run only.

Each navigation renders 220 results and a 32 KiB hero image. Seven offscreen gallery images total 294 KiB. The synthetic ad and tracker images add 120 KiB. The gallery mounts image slots before assigning URLs, so document-start handlers can set native lazy loading. Parser-preloaded images on real sites may start downloading before those handlers run. One click adds 200 results. The harness then switches to a second tab and back.

Each run visits all selected scenarios, reversing their order on alternate runs. The main document always loads from the server. The cold visit uses new asset URLs. The warm visit reuses them in the same WebView. Connections and the browser process can stay warm across samples.

| Scenario | Renderer CPU slowdown | Added latency | Download | Upload |
|---|---:|---:|---:|---:|
| normal | 1× | 0 ms | Uncapped | Uncapped |
| network | 1× | 150 ms | 200,000 B/s | 96,000 B/s |
| cpu | 4× | 0 ms | Uncapped | Uncapped |
| combined | 4× | 150 ms | 200,000 B/s | 96,000 B/s |

These limits apply to the measured tab. Native host scheduling, GPU work and the sidebar run at the device's usual speed. The fixture does not call a live search provider or run an AI model.

## Reading the output

The terminal prints per-visit results and a median table. The optional JSON contains raw samples, nearest-rank p50 and p95 by mode, scenario and cache state, and one launch sample per mode. With fewer than 20 samples the nearest-rank p95 is the maximum. Use larger runs to assess the tail.

- `ttfbMs`, `domMs` and `loadMs` are navigation start to first byte, DOMContentLoaded completion and load completion. `resultsMs` records when the result elements enter the document.
- `fcpMs` and `lcpMs` record first and largest contentful paint before the click. `blockingMs` sums long-task time above 50 ms through the interaction.
- `eventMs` is the slowest observed Event Timing entry for the click. Values below the engine's 16 ms reporting threshold can be missing. A single lab interaction cannot establish field INP. `clickFrameMs` and `switchMs` time the click and return-to-tab command to the second animation frame. These approximate rendering readiness and exclude any remaining compositor delay.
- `taskMs` measures renderer task time during navigation and interaction when the counter remains monotonic. `heapBytes` samples JavaScript heap use in the target renderer. Neither metric covers the entire application.
- `bodyBytes` counts response payloads served by the fixture before switching tabs. `transferBytes` uses browser Resource Timing, including estimated headers. `cacheHits` counts resources with encoded bytes and zero network transfer.
- `photo`, `ad` and `tracker` are server request counts. The harness checks filtering, the media element's autoplay and preload attributes, and hero image caching. On the first warm pass in modes with deferred media it also scrolls to verify that the gallery loads. That final scroll is outside the measurements.

The fixture deliberately contains a large share of optional resources. Its savings show the effect of those controls on this workload. Actual page weights, interactivity, third-party dependencies and available bandwidth vary by site.

## Sidebar checks

After the timed visits, control and Data Saver runs toggle the tab sidebar twelve times. The renderer must return to its original width, without an intermediate viewport width. This checks layout stability. A flash in the desktop compositor can still occur between two renderer frames.
