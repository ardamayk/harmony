#!/usr/bin/env bash
# Disposable Harmony instance for verification: its own ports, database and
# Managed Storage, so it never touches the developer's :8090/:3000 or server/data.
#   harmony-verify.sh up       start Music Server + Vite, seed the demo library
#   harmony-verify.sh doctor   read-only: is this instance worth driving?
#   harmony-verify.sh down     stop what `up` started, delete instance data, keep evidence
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../../../.." && pwd)"
BASE="$ROOT/target/verify-harmony"
RUN="$BASE/run"
EVIDENCE="$BASE/evidence"
SERVER_PORT="${VERIFY_SERVER_PORT:-18090}"
WEB_PORT="${VERIFY_WEB_PORT:-4173}"
# The Music Server accepts writes only from Origins :3000 and :4173 (server/src/config.rs).
SERVER_URL="http://127.0.0.1:$SERVER_PORT"
WEB_URL="http://127.0.0.1:$WEB_PORT"

health() { curl -s --max-time 2 "$SERVER_URL/api/v1/health"; }

portOwner() { ss -ltnp 2>/dev/null | awk -v p=":$1" '$4 ~ p"$"'; }

up() {
	if [[ -f "$RUN/server.pid" ]]; then
		echo "An instance is already recorded in $RUN; run down first." >&2
		exit 1
	fi
	for port in "$SERVER_PORT" "$WEB_PORT"; do
		if [[ -n "$(portOwner "$port")" ]]; then
			echo "Port $port is taken by a process this script did not start:" >&2
			portOwner "$port" >&2
			exit 1
		fi
	done
	mkdir -p "$RUN/managed" "$EVIDENCE"

	# Public demo account from .env.example; no Sentry, no online lookups.
	(
		cd "$ROOT/server"
		env -u SENTRY_DSN -u DESKTOP_SENTRY_DSN \
			SERVER_ADDR="127.0.0.1:$SERVER_PORT" \
			DATABASE_PATH="$RUN/app.db" MANAGED_STORAGE_PATH="$RUN/managed" \
			MANAGED_STORAGE_RESERVE_BYTES=0 \
			AUTH_USERNAME=demo AUTH_PASSWORD=demo \
			ARTIST_INFO_ENABLED=false LYRICS_LOOKUP_ENABLED=false \
			setsid cargo run --quiet -p earthly-music-server >"$RUN/server.log" 2>&1 &
		echo $! >"$RUN/server.pid"
	)
	echo "Waiting for the Music Server (first build can take minutes)…"
	for _ in $(seq 1 1800); do
		[[ "$(health)" == *'"status":"ok"'* ]] && break
		kill -0 "$(cat "$RUN/server.pid")" 2>/dev/null || { tail -30 "$RUN/server.log" >&2; exit 1; }
		sleep 0.5
	done
	[[ "$(health)" == *'"status":"ok"'* ]] || { echo "Music Server never became healthy" >&2; exit 1; }

	(
		cd "$ROOT/web"
		VITE_PROXY_TARGET="$SERVER_URL" setsid "$ROOT/node_modules/.bin/vp" dev \
			--host 127.0.0.1 --port "$WEB_PORT" --strictPort >"$RUN/web.log" 2>&1 &
		echo $! >"$RUN/web.pid"
	)
	for _ in $(seq 1 120); do
		curl -sf --max-time 2 "$WEB_URL/" >/dev/null && break
		sleep 0.5
	done

	echo "Seeding the demo library…"
	(cd "$ROOT" && SEED_URL="$SERVER_URL" node --no-warnings scripts/seed-demo-library.ts) >"$RUN/seed.log" 2>&1 \
		|| { tail -30 "$RUN/seed.log" >&2; exit 1; }

	# shortcut: the global playwright-cli wants a Chromium revision this machine lacks,
	# so point it at the newest installed one; drop this once `playwright-cli install-browser` is run.
	local exe
	exe="$(ls -d "$HOME"/.cache/ms-playwright/chromium-*/chrome-linux64/chrome 2>/dev/null | sort -V | tail -1)"
	[[ -n "$exe" ]] || { echo "No Chromium under ~/.cache/ms-playwright; run playwright-cli install-browser chromium" >&2; exit 1; }
	printf '{"browser":{"browserName":"chromium","launchOptions":{"executablePath":"%s","headless":true}}}\n' "$exe" >"$RUN/pw.config.json"
	playwright-cli -s=verify-harmony open --config="$RUN/pw.config.json" "$WEB_URL/" >/dev/null
	echo "browser session verify-harmony open at $WEB_URL"
	doctor
}

doctor() {
	local ok=1
	local h
	h="$(health || true)"
	if [[ "$h" == *'"status":"ok"'* ]]; then echo "server  ok   $SERVER_URL"; else echo "server  DOWN $SERVER_URL"; ok=0; fi
	if [[ -f "$RUN/server.pid" ]] && kill -0 "$(cat "$RUN/server.pid")" 2>/dev/null; then
		echo "owner   ok   server pid $(cat "$RUN/server.pid") started by this script"
	else
		echo "owner   NO   no live server started by this script"; ok=0
	fi
	if curl -sf --max-time 2 "$WEB_URL/" >/dev/null; then echo "web     ok   $WEB_URL"; else echo "web     DOWN $WEB_URL"; ok=0; fi
	local albums
	local jar
	jar="$(mktemp)"
	curl -s --max-time 3 -c "$jar" -H 'content-type: application/json' \
		-d '{"username":"demo","password":"demo"}' "$SERVER_URL/api/v1/auth/login" >/dev/null || true
	albums="$(curl -s --max-time 3 -b "$jar" "$SERVER_URL/api/v1/library/albums" | grep -o '"trackCount"' | wc -l || true)"
	rm -f "$jar"
	echo "library $albums albums (signed in as demo)"
	[[ "$albums" -gt 0 ]] || ok=0
	echo "data    $RUN"
	echo "proof   $EVIDENCE"
	[[ $ok == 1 ]]
}

down() {
	playwright-cli -s=verify-harmony close >/dev/null 2>&1 || true
	for name in web server; do
		local f="$RUN/$name.pid"
		[[ -f "$f" ]] || continue
		local pid
		pid="$(cat "$f")"
		kill -TERM -- "-$pid" 2>/dev/null || true
		for _ in $(seq 1 50); do kill -0 -- "-$pid" 2>/dev/null || break; sleep 0.1; done
		kill -KILL -- "-$pid" 2>/dev/null || true
	done
	rm -rf "$RUN"
	echo "Stopped. Evidence kept in $EVIDENCE"
}

case "${1:-}" in
	up) up ;;
	doctor) doctor ;;
	down) down ;;
	*) echo "usage: $0 up|doctor|down" >&2; exit 2 ;;
esac
