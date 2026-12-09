# Play an album

From an album page the user starts the whole album. The server-side queue fills with its tracks, the first one plays, and the player bar and Queue panel show it.

## Sub-features

- `album-play`: Play replaces the queue with the album and starts track 1.
- `album-queue`: Queue album adds the album after the current queue.
- `track-row-play`: clicking a track row plays from that track.

## How to get to it (user POV)

- Albums → album card → `Play` (or `Queue album`).
- Click a row in the album's track table.

## Driving it with playwright-cli

Preconditions: signed in ([sign-in.md](sign-in.md)), and the queue is empty (`Queue is empty` in `complementary "Queue"`).

- **Open the album.** Run `P click 'getByRole("link",{name:"First Light The Sine Waves 2026"})'`. The heading `First Light` appears with `4 tracks · 2m`.
- **Play.** Run `P click 'getByRole("main").getByRole("button",{name:"Play",exact:true})'`, then wait about 3 s. In `region "Now playing"` the title reads `Dawn Chorus` / `The Sine Waves` / `First Light`. In `region "Playback controls"` the button is `Pause`, and the elapsed-time button has moved past `0:00`.
- **Server queue.** Sign in with curl (see SKILL.md) and `GET /api/v1/playback/queue`. The items are `Dawn Chorus, Paper Boats, Slow Orbit, Last Light`, in that order.
- **Proof.** Save `now-playing.png`, `now-playing.aria.yml` and `queue.json` under `target/verify-harmony/evidence/play-album/`.

## Gotchas

- There are two `Play` buttons: the album's in `main` and the player's in the footer. Scope to `main`.
- No `<audio>` element exists in the DOM. Elapsed time advancing is the playback proof.
- The queue is per server, not per tab. Clear it (`Clear` in the Queue panel) before a journey that expects it empty.
