# Bug log

One entry per root cause: `### BUG-<n> | <status> | <title>`, then `seen`, `bug`, `expected`, `cause`, `fix`, `proof`, one line each.
Same cause again: reopen that entry (`seen` +1, add a `reopen:` line); never a twin. A cause seen twice gets a check, not just an entry.

### BUG-001 | fixed | .gitignore `bin/` rule hid server/src/bin/

seen: 1
bug: server/src/bin/repair-artist-credits.rs was never committed; README and docs/operations say `cargo run --bin repair-artist-credits`, which fails on a fresh clone.
expected: every source file is in git.
cause: .gitignore line 4 was `bin/`, which also matches server/src/bin/.
fix: rule anchored to the root as `/bin/`; file committed.
proof: ardamayk/harmony#188; `git check-ignore server/src/bin/repair-artist-credits.rs` prints nothing.

### BUG-002 | fixed | Moving a helper into @repo/ui broke web tests that replace @repo/ui

seen: 1
bug: once web imported getTrackArtistName/getTrackGenreNames from @repo/ui, 10 tests in -genre-routes.test.tsx and -playlist-routes.test.tsx failed: `No "getTrackGenreNames" export is defined on the "@repo/ui" mock`.
expected: moving a helper from web into @repo/ui leaves tests green.
cause: 10 of 15 web test files mocked @repo/ui with a factory that built the module from scratch, so any export they did not list was missing.
fix: every `vi.mock("@repo/ui", …)` now spreads `importOriginal()` and overrides only what it fakes. Dedupe itself reverted in ardamayk/harmony#188.
proof: rule web/src/test-mocks.test.ts: failed on the 10 scratch mocks, passes now; with the mocks converted, re-importing the helpers from @repo/ui passes the 14 genre/playlist route tests that broke before. web:test 862/862.

### BUG-003 | fixed | Deleting packages/ui/components.json broke ui lint

seen: 1
bug: after deleting packages/ui/components.json, `vp check` in packages/ui went from 5 to 57 warnings.
expected: deleting a file nothing references leaves lint unchanged.
cause: @shadcn/lint reads components.json to find the Tailwind CSS; grep for references cannot see a tool reading a file by convention.
fix: file restored before commit. Limit: no rule; "is this file used" by tools reading config by name has no reliable static check. Class shared with BUG-002 and two grep false positives in the same cleanup (`Failure::fields()` used at server/src/inspect/id3.rs:57, `gojson::nullable` used by radio and playback types): before deleting "unused" code, run the full `mise run check` and `mise run test`, not grep alone.
proof: `vp check` in packages/ui back to 5 warnings; branch chore/dead-code-cleanup full check and test green.
