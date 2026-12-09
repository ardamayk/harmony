#!/usr/bin/env bash
# Runs the Music Server under valgrind memcheck in a container with a generic
# glibc, drives the endpoints the clients hit most from the host, stops it
# gracefully and prints the leak and error summary.
#
# Usage: scripts/valgrind.sh [requests per endpoint, default 200]
# Library: DATABASE_PATH / MANAGED_STORAGE_PATH, default server/data. The
# database is copied first, so the run never writes to it.
# Needs docker and oha. memcheck runs the server ~30x slower.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
REQUESTS="${1:-200}"
PORT="${VALGRIND_PORT:-8096}"
IMAGE=harmony-valgrind
DATABASE="${DATABASE_PATH:-$ROOT/server/data/app.db}"
MANAGED="${MANAGED_STORAGE_PATH:-$ROOT/server/data/managed}"
BINARY="$ROOT/target/debuginfo/release/earthly-music-server"
OUT="$ROOT/target/valgrind"

CARGO_TARGET_DIR="$ROOT/target/debuginfo" CARGO_PROFILE_RELEASE_DEBUG=line-tables-only \
	CARGO_PROFILE_RELEASE_STRIP=none cargo build --quiet --release -p earthly-music-server
docker build --quiet -t "$IMAGE" "$ROOT/scripts/valgrind" >/dev/null

rm -rf "$OUT" && mkdir -p "$OUT/db"
sqlite3 "$DATABASE" ".backup '$OUT/db/app.db'"

# Same absolute paths inside, so the library's stored file paths resolve.
container=$(docker run -d --rm --network host --user "$(id -u):$(id -g)" \
	-v "$BINARY:/server:ro" -v "$ROOT/server:$ROOT/server:ro" -v "$OUT:$OUT" \
	-v "$MANAGED:$MANAGED" -w "$ROOT/server" \
	-e DATABASE_PATH="$OUT/db/app.db" -e MANAGED_STORAGE_PATH="$MANAGED" \
	-e MANAGED_STORAGE_RESERVE_BYTES=0 -e SERVER_ADDR="127.0.0.1:$PORT" \
	"$IMAGE" valgrind --tool=memcheck --leak-check=full \
	--show-leak-kinds=definite,indirect --errors-for-leak-kinds=definite \
	--num-callers=40 --log-file="$OUT/memcheck.txt" /server)
trap 'docker stop -t 120 "$container" >/dev/null 2>&1 || true' EXIT

base="http://127.0.0.1:$PORT"
for _ in $(seq 600); do
	curl -sf "$base/api/v1/health" >/dev/null && break
	sleep 1
done
curl -sf "$base/api/v1/health" >/dev/null || { echo "Music Server did not start; see $OUT/memcheck.txt" >&2; exit 1; }

album=$(curl -s "$base/api/v1/library/albums" | jq -r '[.. | .id? // empty][0]')
track=$(sqlite3 "$OUT/db/app.db" "select track_id from track_sources limit 1")
for path in /api/v1/library/albums "/api/v1/library/albums/$album" \
	"/api/v1/library/tracks?limit=100" /api/v1/library/artists \
	"/api/v1/library/albums/$album/cover?size=256" \
	"/api/v1/library/tracks/$track/waveform" /api/v1/playback/queue \
	/api/v1/playlists /api/v1/radio/stations; do
	codes=$(oha -n "$REQUESTS" -c 4 --no-tui "$base$path" | grep -oE '\[[0-9]{3}\] [0-9]+' | tr '\n' ' ')
	echo "  $codes $path"
done
curl -s -o /dev/null "$base/api/v1/tracks/$track/stream"
curl -s -o /dev/null -r 1000000-2000000 "$base/api/v1/tracks/$track/stream"

docker stop -t 120 "$container" >/dev/null
trap - EXIT
grep -E "ERROR SUMMARY|definitely lost|indirectly lost|possibly lost|Invalid (read|write)|uninitialised|Mismatched" \
	"$OUT/memcheck.txt" | sed 's/^==[0-9]*== //' | sort | uniq -c
echo "Full report: $OUT/memcheck.txt"
