# Harmony feature map

One file per user-facing feature: how a user reaches it, how to drive it with `playwright-cli -s=verify-harmony`, and what end state proves it works. Status says whether the journey has been run end to end against the skill.

| Feature | File | Status |
|---------|------|--------|
| Sign in | [sign-in.md](sign-in.md) | proven 2026-11-23 (fresh up → journey → down) |
| Play an album | [play-album.md](play-album.md) | proven 2026-11-23 (fresh up → journey → down) |
| Search the library | [search.md](search.md) | proven 2026-11-23 |
| Favorite a track | [favorites.md](favorites.md) | proven 2026-11-23 |

Not mapped yet: Managed Import (Settings → Import Music), Artists, Genres, Tracks, Playlists, Radio (needs network), Lyrics, Listen Together, Themes. Add a file when you first verify one of them.
