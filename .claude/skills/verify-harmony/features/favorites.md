# Favorite a track

The heart on a track row (or in the player) adds the track to the Favorites playlist in the sidebar. The heart toggles to remove it again.

## Sub-features

- `favorite-row`: `Add to favorites` in an album's track table.
- `favorite-player`: `Add to favorites` in `region "Now playing"`.
- `favorite-remove`: the same button, now named `Remove from favorites`.

## How to get to it (user POV)

- Album page → track row → heart.
- Sidebar → `navigation "Playlists"` → `Favorites` shows the result.

## Driving it with playwright-cli

Preconditions: signed in, and Favorites is empty. On a fresh `up`, `GET /api/v1/playlists` returns `Favorites` with `trackCount: 0`.

- **Add.** On `First Light`, run `P click 'getByRole("row",{name:/Paper Boats/}).getByRole("button",{name:"Add to favorites"})'`. The row becomes `row "2 Paper Boats 0:40 Remove from favorites"`.
- **See it.** Run `P click 'getByRole("navigation",{name:"Playlists"}).getByRole("link",{name:"Favorites"})'`. The heading is `Favorites` and the list has `row "1 Paper Boats The Sine Waves 0:40 Remove from favorites"`.
- **Persist.** Run `P reload`. The same row is still there.
- **Server.** `GET /api/v1/playlists` shows `Favorites` with `trackCount: 1`.
- **Proof.** Save `after-add.aria.yml`, `favorites-after-reload.aria.yml`, `favorites-after-reload.png` and `playlists.json` under `target/verify-harmony/evidence/favorites/`.

## Gotchas

- `Favorites` also matches other links once more playlists exist, so scope to `navigation "Playlists"`.
- Favorites is per server. A second run on the same instance starts with one favorite: remove it, or use a fresh `up`.
