---
name: verify-harmony
description: Drive a disposable Harmony instance (Rust Music Server + Web Client in headless Chromium) the way a user does and capture proof - screenshots, ARIA snapshots, API state. Use to verify a web UI or API change in the running app, to reproduce a bug report, or when asked to "verify it in the app" / "show proof".
---

# Verify Harmony

Proves Web Client and Music Server behaviour in a throwaway instance: own ports (server `:18090`, Vite `:4173`), own SQLite database and Managed Storage under `target/verify-harmony/run/`, seeded with the synthesized demo library (2 albums, 6 tracks). It never touches `server/data/` or a dev server on `:8090`/`:3000`.

Out of scope: the Desktop Client (Electron + mpv). A UI fix is checked in both clients (CLAUDE.md); say the desktop half is unverified.

## Launch

```bash
.claude/skills/verify-harmony/scripts/harmony-verify.sh up
```

Builds and starts the debug Music Server (first build takes minutes), waits for `/api/v1/health` to say `ok`, starts Vite with `VITE_PROXY_TARGET` pointing at it, seeds the demo library, opens the `verify-harmony` playwright-cli browser session on the app, then runs Doctor. Ready = Doctor exits 0 with `library 2 albums`.

The server runs with sign-in on (public demo account `demo` / `demo` from `.env.example`), Sentry unset, and Artist info and lyrics lookups off, so a run sends nothing outside the machine.

## Doctor

```bash
.claude/skills/verify-harmony/scripts/harmony-verify.sh doctor
```

Read-only. Checks the server is healthy, that its pid is the one `up` started, that Vite answers, and that the signed-in library has albums. Run it first whenever something looks off. A non-zero exit means don't drive this instance: run `down`, then `up`.

## Drive

Use the `verify-harmony` session of `playwright-cli` (see the `playwright-cli` skill for every command). Target elements by role and accessible name, not by `eN` refs, which change on every snapshot:

```bash
P() { playwright-cli -s=verify-harmony "$@"; }
P goto http://127.0.0.1:4173/library/albums
P fill 'getByRole("textbox",{name:"Username"})' demo
P fill 'getByRole("textbox",{name:"Password"})' demo
P click 'getByRole("button",{name:"Sign in"})'
P snapshot            # ARIA tree: read it to find names and to assert state
```

When a name appears twice, scope it to a landmark: the album page's `Play` is `getByRole("main").getByRole("button",{name:"Play",exact:true})`, and the player's `Play`/`Pause` is inside `region "Playback controls"`.

To read server state as the user's session, sign in with curl:

```bash
j=$(mktemp); curl -s -c "$j" -H 'content-type: application/json' \
  -d '{"username":"demo","password":"demo"}' http://127.0.0.1:18090/api/v1/auth/login
curl -s -b "$j" http://127.0.0.1:18090/api/v1/playback/queue
```

Feature journeys live in [`features/`](features/README.md). Follow the journey for the feature you changed. A proof that drives only one entry point is incomplete when the map lists others.

## Evidence

Write each proof to `target/verify-harmony/evidence/<feature>/`:

- `P screenshot --filename=<dir>/<step>.png` shows the visible result. Look at it before you report.
- `P snapshot --filename=<dir>/<step>.aria.yml` gives a text proof that names the exact state.
- An API read (`curl … > <dir>/<thing>.json`) shows the side effect: queue, favorites, playlists, imports.

Proof standards: drive the real user path (no test-only endpoints, no setting state through the API first unless the journey says so). Capture the action and the resulting state, not only the final screen. Verify the server-side effect alongside what is visible. A toast or button state alone is not proof. Never weaken a journey to make it pass. A missing precondition is a failure, and its reason goes in that feature's Gotchas.

## Cleanup

```bash
.claude/skills/verify-harmony/scripts/harmony-verify.sh down
```

Closes the browser session, kills only the process groups `up` recorded, and deletes `target/verify-harmony/run/`. Evidence under `target/verify-harmony/evidence/` is kept (it is gitignored via `/target/`). Run `down` after every failed attempt too.

## Helpers

`scripts/harmony-verify.sh up|doctor|down`. Ports can be overridden with `VERIFY_SERVER_PORT` and `VERIFY_WEB_PORT`, but the web port must stay `4173` or `3000`, because the Music Server accepts writes only from those Origins (`server/src/config.rs`). Any other port fails sign-in with "the Music Server only accepts changes from its own pages".

## Gotchas

- `up` refuses to start if either port is already taken by another process. It never reuses or kills a server it did not start.
- The global `playwright-cli` wants a Chromium revision this machine may lack, so `up` writes `run/pw.config.json` pointing at the newest browser under `~/.cache/ms-playwright/`. If none exists, run `playwright-cli install-browser chromium`.
- Before sign-in the console shows 401s for `/api/v1/playback/state` and `/api/v1/listen-together/session`. Those are expected. Errors after sign-in are findings.
- Headless Chromium plays audio without a DOM `<audio>` element in the page, so prove playback by the player's elapsed time advancing and the `Pause` button, not by querying `audio`.
- `playwright-cli` writes console and snapshot logs to `.playwright-cli/` in the repo root (gitignored).
