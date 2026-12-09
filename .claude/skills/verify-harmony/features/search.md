# Search the library

One search box in the top bar finds albums, artists, genres, playlists and tracks, and shows a Best Match on top.

## Sub-features

- `search-open`: the top-bar button opens the search dialog.
- `search-results`: typing shows grouped options (Best Match, Album, …), and choosing one navigates to it.
- `search-all`: `See all results for “<q>”` opens the full results page.

## How to get to it (user POV)

- Click `Search your library` in the banner.

## Driving it with playwright-cli

Preconditions: signed in.

- **Open.** Run `P click 'getByRole("button",{name:"Search your library"})'`. A `dialog "Search your library"` opens with focus in `combobox "Search your library"`.
- **Query.** Run `P fill 'getByRole("combobox",{name:"Search your library"})' Night` and wait about 2 s. `listbox "Search results"` has `group "Best Match"` and `group "Album"`, each with `option "Night Bus Oscillator Club"`.
- **Navigate.** Run `P click 'getByRole("group",{name:"Album"}).getByRole("option",{name:"Night Bus Oscillator Club"})'`. The dialog closes, the path is `/library/<albumId>`, and the heading is `Night Bus`.
- **Server.** Signed in with curl, `GET /api/v1/library/search?q=Night` returns `albums: [Night Bus]`, `bestMatch.type: album` and `total: 1`.
- **Proof.** Save `results.aria.yml`, `results.png`, `album.aria.yml`, `album.png` and `api.json` under `target/verify-harmony/evidence/search/`.

## Gotchas

- The same option name appears in Best Match and in its type group, so scope the click to a `group`.
- The dialog lists keyboard hints (`Shift ↵` adds to the queue). Plain Enter on a track option plays it, which changes the queue.
