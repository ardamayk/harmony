#!/usr/bin/env bash
# Uploads a Web Client build's hidden source maps to the Owner's Sentry, which
# matches them to minified frames by debug ID (ADR 0043). Without
# SENTRY_AUTH_TOKEN, as in forks, it uploads nothing.
set -euo pipefail
dist="${1:?usage: $0 <web dist directory>}"
if [[ -z "${SENTRY_AUTH_TOKEN:-}" ]]; then
  echo "::notice::SENTRY_AUTH_TOKEN is not set; source maps are not uploaded."
  exit 0
fi
: "${SENTRY_URL:?}" "${SENTRY_ORG:?}" "${SENTRY_PROJECT:?}"
headers=()
# A Sentry behind Cloudflare Access lets CI through with a service token.
if [[ -n "${CF_ACCESS_CLIENT_ID:-}" ]]; then
  headers=(--header "CF-Access-Client-Id:$CF_ACCESS_CLIENT_ID" --header "CF-Access-Client-Secret:${CF_ACCESS_CLIENT_SECRET:?}")
fi
npx --yes @sentry/cli@3.8.2 sourcemaps upload "${headers[@]}" "$dist"
