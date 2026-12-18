#!/usr/bin/env bash
# Switches the local dev Rocket.Chat into push gateway mode with <gateway-url> as its
# gateway: `Push_gateway` is set to the address and `Push_enable_gateway`,
# `Register_Server` and `Cloud_Service_Agree_PrivacyTerms` to true (the server uses a
# gateway only when all three are true), then `Push_enable` is switched off and on,
# which is what makes the server read them again. The server then sends every push as
# `POST <gateway-url>/push/<apn|gcm>/send`. On a server that is not registered with
# Rocket.Chat Cloud the two flags start no registration and no call to Rocket.Chat; the
# `Authorization` header is then `Bearer ` with an empty token.
#
# This touches the whole shared dev server: the pushes of every user with a registered
# push token go to that address while the mode is on (the live tests' alice, bob and
# carol register none). Retries of failed pushes already scheduled keep the old address.
#
# Before its first write it saves the values of the settings it writes (in
# $RUSTKET_DEV_STATE, default ~/.local/state/rustket-dev, one file per server; a later
# run keeps the first file). `--off` writes the saved values back (the server's defaults
# when nothing was saved), makes the server read them again and checks each by reading.
#
# Gateway mode is off on the shared dev server: run `--off` when done.
set -euo pipefail

SERVER="${RUSTKET_TEST_SERVER:-http://localhost:3000}"
SERVER="${SERVER%/}"
WRITTEN=(Push_gateway Push_enable_gateway Register_Server Cloud_Service_Agree_PrivacyTerms Push_enable)
STATE_DIR="${RUSTKET_DEV_STATE:-${XDG_STATE_HOME:-$HOME/.local/state}/rustket-dev}"
SAVED="$STATE_DIR/setup-push-gateway.$(printf '%s' "$SERVER" | sed 's#^[a-z]*://##; s#[^A-Za-z0-9.-]#_#g').json"

die() { echo "setup-push-gateway: $*" >&2; exit 1; }
json() { python3 -c "import sys,json; d=json.load(sys.stdin); print($1)"; }

usage="usage: $0 <gateway-url> | --off"
[ $# -eq 1 ] || die "$usage"
if [ "$1" != "--off" ]; then
  # One line, http(s), no trailing slash (the server appends /push/...); as a JSON string.
  GATEWAY=$(python3 -c '
import json, sys, urllib.parse
u = sys.argv[1].rstrip("/")
p = urllib.parse.urlsplit(u)
if p.scheme not in ("http", "https") or not p.hostname or any(c.isspace() for c in u):
    sys.exit(1)
print(json.dumps(u))' "$1") || die "not an http(s) address: $1"
fi

login=$(curl -sSf -X POST "$SERVER/api/v1/login" -H 'content-type: application/json' \
  -d '{"user":"admin","password":"adminpass"}') || die "admin login to $SERVER failed"
UID_=$(printf '%s' "$login" | json 'd["data"]["userId"]')
TOKEN=$(printf '%s' "$login" | json 'd["data"]["authToken"]')
CODE=$(printf '%s' adminpass | sha256sum | cut -d' ' -f1)
H=(-H "X-User-Id: $UID_" -H "X-Auth-Token: $TOKEN" -H 'content-type: application/json'
  -H 'x-2fa-method: password' -H "x-2fa-code: $CODE")
trap 'curl -s -X POST "$SERVER/api/v1/logout" "${H[@]}" >/dev/null' EXIT

set_setting() {
  curl -s -X POST "$SERVER/api/v1/settings/$1" "${H[@]}" -d "{\"value\":$2}" | grep -q '"success":true' \
    || die "failed to set $1"
}
# A setting's value as JSON.
get_setting() {
  local out
  out=$(curl -sSf "$SERVER/api/v1/settings/$1" "${H[@]}") || die "failed to read $1"
  printf '%s' "$out" | json 'json.dumps(d["value"])'
}
# Sets $1 to $2 unless it holds it, then checks by reading.
put() {
  [ "$(get_setting "$1")" = "$2" ] || set_setting "$1" "$2"
  [ "$(get_setting "$1")" = "$2" ] || die "$1 does not hold $2"
}
# The server reads the gateway settings only when `Push_enable` changes (or at a start).
# Its settings cache follows the database after a short delay, hence the pauses.
reconfigure() {
  sleep 3
  set_setting Push_enable false
  sleep 3
  set_setting Push_enable "$1"
  [ "$(get_setting Push_enable)" = "$1" ] || die "Push_enable does not hold $1"
}
show() {
  for k in "${WRITTEN[@]}"; do echo "  $k = $(get_setting "$k")"; done
}

if [ "$1" = "--off" ]; then
  defaults='{"Push_gateway": "https://gateway.rocket.chat", "Push_enable_gateway": true,
    "Register_Server": false, "Cloud_Service_Agree_PrivacyTerms": false, "Push_enable": true}'
  if [ -f "$SAVED" ]; then src=$SAVED; else src=-; fi
  value() {
    python3 -c 'import sys,json; f=sys.argv[1]; d=json.load(sys.stdin if f=="-" else open(f)); print(json.dumps(d[sys.argv[2]]))' \
      "$src" "$1" <<<"$defaults"
  }
  for k in Push_gateway Push_enable_gateway Register_Server Cloud_Service_Agree_PrivacyTerms; do
    put "$k" "$(value "$k")"
  done
  reconfigure "$(value Push_enable)"
  if [ -f "$SAVED" ]; then
    rm -f "$SAVED"
    rmdir "$STATE_DIR" 2>/dev/null || true
    echo "gateway mode off, saved settings restored:"
  else
    echo "gateway mode off, the server's defaults written (nothing saved in $SAVED):"
  fi
  show
  exit 0
fi

# Save what this script overwrites, once, before the first write.
if [ ! -f "$SAVED" ]; then
  mkdir -p "$STATE_DIR"
  {
    echo '{'
    sep=
    for k in "${WRITTEN[@]}"; do
      printf '%s"%s": %s\n' "$sep" "$k" "$(get_setting "$k")"
      sep=,
    done
    echo '}'
  } >"$SAVED.tmp"
  python3 -c 'import sys,json; json.load(open(sys.argv[1]))' "$SAVED.tmp" || die "could not save the settings"
  mv "$SAVED.tmp" "$SAVED"
fi

put Push_gateway "$GATEWAY"
put Push_enable_gateway true
put Register_Server true
put Cloud_Service_Agree_PrivacyTerms true
reconfigure true
echo "gateway mode on; switch it off with --off:"
show
