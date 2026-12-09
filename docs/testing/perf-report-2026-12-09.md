# Performance and memory report — 2026-12-09

What was measured, on what, and what it found. Machine: AMD Ryzen 7 7800X3D (8 cores / 16 threads), 30 GB RAM, CachyOS (Linux 7.3). Baseline: the previous release's commit `d1349eb`, built the same way with the same embedded assets; change: this commit. Every timed number is the median of three runs after a warm-up.

Data sets:

- **Dev library** `server/data/app.db`: 163 Tracks, 10 Albums, 19 Artists, the same as the October baseline in [perf-baselines.md](perf-baselines.md). Its Tracks point at a repository path that no longer exists, so covers, waveforms and streams cannot be read from it.
- **Demo library** from the `verify-harmony` seed: 6 Tracks with real files, one of them replaced by a 127 MB FLAC for the stream test. Used for covers, waveform, streaming, the CDP check and the leak scans.

## Summary

| Area | Result |
|---|---|
| Server latency, 12 endpoints | Every p95 ≤ 7 ms, p99 ≤ 9 ms, 0 errors; no endpoint changed by more than noise against the baseline |
| Server footprint | Startup ≈ 100 ms, idle 19 MB / 0 % CPU, peak under load 39 MB, no disk writes; same as the baseline |
| Streaming | 254 MB/s, peak memory 33 MB for a 127 MB file (does not grow with the file) |
| Server memory leak | None: 210 000 requests, memory flat at 37–38 MB after the first round |
| Server and core memory safety | AddressSanitizer + LeakSanitizer over 574 tests: no invalid access; one leak, in a test fixture, fixed |
| Web Client, desktop Lighthouse | Every page within budget (LCP ≤ 1.3 s, TBT ≤ 26 ms, CLS ≤ 0.025) once React's profiling build was removed |
| Web Client, memory and layout (CDP) | No leak: DOM nodes, listeners, detached nodes flat over 30 rounds of page changes; 0 layout shift; page changes settle in 30–36 ms |
| Session cookie | `HttpOnly`, `SameSite=Lax`, not readable from scripts |
| Bundle | Initial JS + CSS 396 KB gzip, unchanged once the profiling build was removed |

## Found and fixed

1. **React's profiling build made the Tracks page 4–5× slower to become interactive.** It was added earlier today so `<Profiler>` could report commit durations in production. Lighthouse, Tracks page: TBT 16 → 90 ms (desktop) and 430 → 860 ms (mobile), all three runs agreeing; without it, back to 15–26 ms and 450–520 ms. Removed, with the `client.react.commit` metric; long animation frames (`client.frame.long`) report the same stutters at no cost.
2. **A 2 MiB buffer leaked in a server test** (`external_source` artwork limits test used `Box::leak`), which failed the LeakSanitizer run. Replaced with a zeroed `static`.
3. **Desktop LCP p95 14.3 s came from one start before the network was up.** Of the 6 Desktop LCP samples in 14 days, five are 0.2–2.0 s; the sixth, 18.4 s, is the start at login after a reboot. The journal shows it: Harmony started 31.8 s after boot, its update check failed with `ERR_NAME_NOT_RESOLVED` at 33.4 s, Wi-Fi came up at 41.3 s, and the Music Server saw the first request from that client at 15:05:12 UTC — about 18 s after the window opened. With only 6 samples, p95 is that one start. Reproduced in Chromium by failing every API call for the first 8 s: the page showed "You need an invite link" for good (LCP 1.0 s, on that text), because Listen Together took "no answer" for "a visitor" and queries gave up after three quick tries. Now queries retry an unreachable Music Server (no answer, or 502–504 from the Desktop core) up to 12 times at most 4 s apart, and Listen Together stays blank and asks again; the same run fills the library by itself at 10.1 s, 2 s after the network returns. A normal Desktop start measured over CDP: LCP 1.33 s (an album cover).
4. **The Queue equalizer cost 8.7 % of one core while playing.** Measured in the Desktop Client with nothing playing, by switching only that animation on: main 1.7 %, GPU process 4.8 %, renderer 2.2 %, against 0 % without it. Its smooth curve made the compositor draw every display frame for three 2 px bars. `steps(4)` draws a few times a second: 2.5 % (main 0.2, GPU 0.9, renderer 1.3).
5. **The dev library pointed at files that no longer exist**, so `perf:server-load` reported covers, waveform and stream as 100 % errors. `server/data` is now the royalty-free demo library (`mise run seed:demo`, 6 Tracks with covers); the old database is kept as `server/data/app.before-demo-library-20261209.sqlite`. On it every endpoint answers with 0 errors, p95 ≤ 3.9 ms.

## Open

- **Desktop Client while playing**: about 14 % of one core before the equalizer change (renderer 5.4 %, GPU 4.7 %, main 1.7 %, core 1.1 %, mpv 0.7 %); paused, every process is at 0–0.1 %. The rest of the playing cost is the player bar re-rendering four times a second for the progress clock (about 4 layouts/s, main thread ≈ 2 %). Not measured again with the equalizer change while playing, to keep the user's speakers silent.
- **Mobile Lighthouse misses LCP (4.5–5.6 s) and, on Tracks, TBT (≈ 500 ms)**, as it did before. Mobile is not a target platform ([design-rules.md](../design-rules.md)); listed for completeness.

## Server — `perf:server-load`

1000 requests per endpoint, 8 concurrent. Latency in ms.

| Endpoint | p50 | p90 | p95 | p99 | Baseline p95 | p95 Δ | req/s | Baseline req/s | Errors |
|---|---|---|---|---|---|---|---|---|---|
| health | 1.5 | 2.8 | 3.3 | 4.4 | 3.2 | +3 % | 4582 | 4696 | 0 |
| albums list | 2.0 | 2.4 | 2.7 | 3.7 | 2.6 | +4 % | 4003 | 4040 | 0 |
| album detail | 2.2 | 2.8 | 3.1 | 4.1 | 3.1 | 0 % | 3490 | 3462 | 0 |
| tracks list (100) | 4.9 | 6.2 | 6.8 | 8.4 | 7.0 | −3 % | 1560 | 1535 | 0 |
| artists list | 1.0 | 1.4 | 1.6 | 2.2 | 1.7 | −6 % | 7291 | 7251 | 0 |
| search | 1.0 | 1.3 | 1.4 | 2.1 | 1.5 | −7 % | 8118 | 8294 | 0 |
| queue | 1.3 | 1.8 | 2.0 | 2.7 | 2.0 | 0 % | 5777 | 5816 | 0 |
| playlists | 0.9 | 1.9 | 2.3 | 4.2 | 2.2 | +5 % | 6958 | 6920 | 0 |
| radio stations | 0.8 | 1.1 | 1.2 | 1.6 | 1.2 | 0 % | 9755 | 9531 | 0 |
| cover 64 (demo) | 0.8 | 1.0 | 1.1 | 1.5 | – | – | 10392 | – | 0 |
| cover 512 (demo) | 0.8 | 1.2 | 1.4 | 2.2 | – | – | 9244 | – | 0 |
| waveform (demo) | 1.0 | 1.4 | 1.5 | 2.1 | – | – | 7620 | – | 0 |

The ±3–7 % differences flip sign between endpoints and between runs: noise. Throughput by rising concurrency was not measured.

| Phase | Change | Baseline |
|---|---|---|
| Startup, warm | 101–107 ms | 101–105 ms |
| Idle, 15 s | 19 MB, 0.0 % CPU, 0 disk writes | 19 MB, 0.0 % CPU, 0 disk writes |
| Under load | peak 38–39 MB, 362–364 % of one core | peak 38–39 MB, 366–368 % |
| Stream, 127 MB FLAC (demo) | 254 MB/s, peak 33 MB, 0 disk reads (page cache) | – |

`perf:snapshot` (30 s per phase): idle 0.0 % CPU, 18 MB; streaming one Track at playback speed 1.4 % CPU, 20 MB.

## Server — memory

- **Soak**: 20 rounds of 3 500 requests each to tracks list, album detail and queue (210 000 requests). PSS after each round, in MB: 35.9, 36.0, 36.0, 37.0, 37.2, 37.7, 37.4, 37.5, 37.4, 37.8, 37.6, 37.9, 37.8, 38.4, 37.7, 37.7, 37.7, 37.7, 37.9, 37.8. Flat after warm-up: no leak.
- **heaptrack** (55 000 requests and six 127 MB streams): peak heap 11 MB. At exit 742 KB is still allocated: SQLite's page cache and pool, tracing's globals, TLS roots, and a few whole response buffers (multiples of 16 KB) from the last requests. With 1 000 instead of 5 000 requests per endpoint it is 238 KB; the soak shows none of it accumulates while the server runs.
- **valgrind memcheck** (`mise run server:valgrind`, demo library — in a scratch copy and again as the dev library —, 200 requests to each of 9 endpoints and 2 streams): definitely lost 0, indirectly lost 0, possibly lost 280 bytes in 3 blocks (statics held at exit). One "conditional jump depends on uninitialised value", inside the `http` crate's header-name hash while building an error response: it fills an uninitialised scratch buffer before reading it, which memcheck cannot follow. valgrind cannot run on the host: CachyOS's znver4 glibc uses AVX-512 in the dynamic loader, which valgrind 3.25 cannot decode (SIGILL). The task runs it in an Arch Linux container with the generic glibc and its debug symbols, on the same binary.
- **AddressSanitizer + LeakSanitizer** (`RUSTC_BOOTSTRAP=1 RUSTFLAGS=-Zsanitizer=address`, separate target dir): the Music Server's 320 unit tests and 97 integration tests, and the Desktop core's 254 unit tests and 51 integration tests. No invalid memory access; the one leak is described above.

## Web Client — Lighthouse (`web:lighthouse`)

Desktop profile, dev library, built Music Server. LCP and TBT in ms.

| Page | LCP base | LCP change | TBT base | TBT change | CLS |
|---|---|---|---|---|---|
| /library/albums | 1093 | 1055 | 0 | 0 | 0.025 |
| /library/artists | 1411 | 1302 | 0 | 0 | 0.025 |
| /library/tracks | 1137 | 1191 | 16 | 20–26 ¹ | 0.000 |
| /playlists | 1021 | 980 | 0 | 0 | 0.001 |
| /radio | 1034 | 1014 | 0 | 0 | 0.002 |

¹ Without the profiling build; with it, 90 ms. TTFB is 0 ms on every page (local server). Budgets: LCP ≤ 2.5 s, TBT ≤ 200 ms, CLS ≤ 0.1, TTFB ≤ 800 ms.

## Web Client — CDP check (`web:cdp-check`)

`web/scripts/cdp-check.ts` drives a muted headless Chromium over the Chrome DevTools Protocol against the demo library: 10 rounds of Albums → Artists → Genres → Tracks → Playlists → Home, then 30 s of playback.

| Check | Result (3 runs agree) |
|---|---|
| Session cookie | `harmony_session` HttpOnly, SameSite=Lax; `document.cookie` empty. Secure is checked only over https. |
| Page change, click to network idle | 30–36 ms median per page, 0–2 layouts each |
| Layout shift over all page changes | 0.000 |
| JS heap after GC, rounds 2 → 10 | 8.0 → 8.9 MB |
| DOM nodes / event listeners / documents / detached nodes | 478 → 478 / 260 → 260 / 4 → 4 / 1 → 1 |
| JS heap over 30 s of playback | 10.4 → 10.8 MB |

Over 30 rounds the heap grows 1.8 MB. A heap snapshot diff between rounds 5 and 25 puts it in V8's compiled code (`InstructionStream`, `Code`, `FeedbackVector`), DevTools' own network records (only there because CDP is attached) and the browser's performance entry buffer; the app's own objects grew 9 KB. Not a leak.

## Production — Sentry, last 14 days

| Measurement | Client | n | p50 | p95 | max |
|---|---|---|---|---|---|
| playback.load.duration | Desktop core | 20 | 348 ms | 3.07 s | 4.62 s |
| media.stream.server_wait_longest | Desktop core | 31 | 295 ms | 592 ms | 648 ms |
| track.stream.ttfb | Music Server | 71 | 7.6 ms | 116 ms | 414 ms |
| cover.scale.duration | Music Server | 79 | 0.7 ms | 30 ms | 115 ms |
| client.page.lcp | Desktop | 6 | 1.7 s | 14.3 s | 18.4 s |
| client.page.fcp | Desktop | 6 | 270 ms | 661 ms | 776 ms |
| client.interaction.inp | Desktop | 13 | 48 ms | 195 ms | 272 ms |
| client.image.load | Web | 18 | 220 ms | 377 ms | 385 ms |
| client.page.cls | both | 7 | 0 | 0 | 0 |

The Desktop playback numbers predate v0.1.37, which streams over one warm HTTP/2 connection; compare `playback.load.duration` and `media.stream.server_wait_longest` once it has been used for a while.

## What is measured, after this change

- **Music Server**: a Sentry transaction for every request (sample rate 1.0), spans for each SQL query, outbound request, cover scaling, waveform generation, import and yt-dlp step; distributions for stream time to first byte and body, cover scaling, waveform, import and outbound requests.
- **Desktop core**: a transaction per Track load and per media stream, with spans for closing the previous Track, opening the file and the first byte; distributions for load time, stream time and the longest server and player waits.
- **Web and Desktop renderer**: TTFB, FCP, LCP, CLS, INP, playback start and takeover, page change time, cover and photo load time, long animation frames, and now each Music Server call as the client saw it (`client.api.request`). Each is labelled with the page's route template, or for API calls the Music Server route, never a concrete ID.

Not instrumented, on purpose: individual functions and React renders. Per-function timing adds work to every call and noise to every trace, and React's commit timing needs its profiling build, which cost more than it measured (above).
