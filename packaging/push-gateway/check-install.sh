#!/usr/bin/env bash
# Installs a push gateway package in a clean container of its distribution family and
# checks what the package promises: the service's user, the configuration directory,
# the unit file, and that the installed binary, run as that user, serves /healthz,
# reaches an HTTPS upstream with this distribution's CA certificates and stops cleanly;
# then that a removal leaves the administrator's files. Run as root in the container:
#
#   docker run --rm -v "$PWD/packaging/push-gateway/check-install.sh:/check.sh:ro" \
#     -v <dir with the package>:/pkg:ro debian:12 bash /check.sh /pkg/<file>.deb
#
# The unit itself runs under a real systemd in .github/workflows/push-gateway.yml.
set -euo pipefail

PKG="$1"
NAME=rustket-push-gateway
ETC="/etc/$NAME"
PORT=18787
# Any HTTPS host with a certificate of a public CA: the relay must get an HTTP answer.
UPSTREAM="${CHECK_UPSTREAM:-https://api.github.com}"

fail() {
    echo "FAILED: $*" >&2
    exit 1
}

case "$PKG" in
    *.deb)
        export DEBIAN_FRONTEND=noninteractive
        # Ubuntu's container images leave /usr/share/doc out; the example configuration
        # is documentation.
        rm -f /etc/dpkg/dpkg.cfg.d/excludes
        apt-get update -qq
        apt-get install -y -qq --no-install-recommends "$PKG" >/dev/null
        remove() { apt-get remove -y -qq "$NAME" >/dev/null; }
        tool() { apt-get install -y -qq --no-install-recommends "$1" >/dev/null; }
        ;;
    *.rpm)
        # Container images switch documentation off (tsflags=nodocs); the example
        # configuration is documentation.
        dnf install -y -q --setopt=tsflags= "$PKG" >/dev/null
        remove() { dnf remove -y -q "$NAME" >/dev/null; }
        tool() { dnf install -y -q "$1" >/dev/null; }
        ;;
    *) fail "not a package: $PKG" ;;
esac
# setpriv runs a command as the service's user; some images leave it out.
command -v setpriv >/dev/null || tool util-linux
command -v setpriv >/dev/null || fail "setpriv is missing in this image (util-linux)"
as_service() { setpriv --reuid="$NAME" --regid="$NAME" --init-groups -- "$@"; }

getent passwd "$NAME" >/dev/null || fail "no user $NAME"
getent group "$NAME" >/dev/null || fail "no group $NAME"
[ "$(stat -c '%a %U %G' "$ETC")" = "750 root $NAME" ] || fail "$ETC is $(stat -c '%a %U %G' "$ETC")"
[ -x "/usr/bin/$NAME" ] || fail "no /usr/bin/$NAME"
[ -f "/usr/lib/systemd/system/$NAME.service" ] || fail "no unit file"
[ -f "/usr/share/doc/$NAME/config.example.toml" ] || fail "no example configuration"
ls "/usr/share/doc/$NAME"/THIRD-PARTY-NOTICES.txt* >/dev/null || fail "no third-party notices"
[ ! -e "$ETC/config.toml" ] || fail "the package installed a configuration"

# The example with its optional keys switched on must be a valid configuration.
head -c 24 /dev/urandom | od -An -tx1 | tr -d ' \n' >"$ETC/path_secret"
sed -e 's/^# allow_from = /allow_from = /' "/usr/share/doc/$NAME/config.example.toml" >"$ETC/example.toml"
chown "root:$NAME" "$ETC/path_secret" "$ETC/example.toml"
chmod 0640 "$ETC/path_secret" "$ETC/example.toml"
[ "$(as_service "/usr/bin/$NAME" --check "$ETC/example.toml")" = ok ] || fail "--check refused the example"
rm "$ETC/example.toml"

printf 'listen = "127.0.0.1:%s"\npath_secret_file = "%s/path_secret"\nupstream = "%s"\n' \
    "$PORT" "$ETC" "$UPSTREAM" >"$ETC/config.toml"
chown "root:$NAME" "$ETC/config.toml"
chmod 0640 "$ETC/config.toml"
[ "$(as_service "/usr/bin/$NAME" --check "$ETC/config.toml")" = ok ] || fail "--check refused the configuration"
# Somebody else must not be able to read the secrets.
if setpriv --reuid=65534 --regid=65534 --clear-groups -- cat "$ETC/path_secret" >/dev/null 2>&1; then
    fail "another user can read $ETC/path_secret"
fi

# request <method> <path> [body]: prints the status code, then the body.
request() {
    local body="${3:-}" status line
    exec 3<>"/dev/tcp/127.0.0.1/$PORT" || return 1
    printf '%s %s HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: application/json\r\nContent-Length: %s\r\nConnection: close\r\n\r\n%s' \
        "$1" "$2" "${#body}" "$body" >&3
    IFS= read -r status <&3 || true
    while IFS= read -r line <&3 && [ "${line%$'\r'}" != "" ]; do :; done
    echo "${status#* }" | cut -d' ' -f1
    cat <&3 || true
    exec 3<&- 3>&-
}

# setpriv itself in the background (not the function): it becomes the gateway, so $! is
# the gateway's process.
setpriv --reuid="$NAME" --regid="$NAME" --init-groups -- "/usr/bin/$NAME" "$ETC/config.toml" 2>/tmp/gateway.log &
pid=$!
health=""
for _ in $(seq 1 50); do
    health="$(request GET /healthz 2>/dev/null | tr '\n' ' ' || true)"
    [ "$health" != "200 ok" ] || break
    sleep 0.2
done
[ "$health" = "200 ok" ] || { cat /tmp/gateway.log >&2; fail "/healthz answered '$health'"; }
[ "$(stat -c %U "/proc/$pid")" = "$NAME" ] || fail "the gateway runs as $(stat -c %U "/proc/$pid")"

secret="$(cat "$ETC/path_secret")"
relay="$(request POST "/k/$secret/push/gcm/send" '{"token":"package-check","options":{}}' | head -1)"
kill -TERM "$pid"
rc=0
wait "$pid" || rc=$?
cat /tmp/gateway.log
case "$relay" in
    4??) ;;
    *) fail "the relay to $UPSTREAM answered '$relay' (502: no connection or no trusted certificate)" ;;
esac
[ "$rc" = 0 ] || fail "the gateway exited with $rc after SIGTERM"

remove
[ ! -e "/usr/bin/$NAME" ] || fail "the binary is left after the removal"
[ ! -e "/usr/lib/systemd/system/$NAME.service" ] || fail "the unit file is left after the removal"
[ -f "$ETC/config.toml" ] && [ -f "$ETC/path_secret" ] || fail "the removal deleted the administrator's files"
echo "ok: $(basename "$PKG") (relay answered $relay)"
