# Push gateway (`rustket-push-gateway`)

A Rocket.Chat server sends every push notification to one gateway: the first
line of its setting `Push_gateway`. Rocket.Chat's hosted gateway
(`https://gateway.rocket.chat`) serves only the official store apps. Rustket's
own gateway is a relay that the server is pointed at instead: what belongs to
Rustket's Android app goes out through Firebase Cloud Messaging (FCM) from
Rustket's own Firebase project; everything else (the official apps, iOS) is
forwarded byte for byte, with the server's own `Authorization` header, to
Rocket.Chat's gateway. Colleagues who use the official apps on the same server
keep getting their pushes.

It is a small service for one or a few workspaces, run beside the Rocket.Chat
server on a private address. It is not a public service: its only protection is
the secret in its path (and, optionally, the workspace list).

The crate is `crates/rustket-push-gateway`: a library (everything, tested) and a
binary of the same name. It depends on no other crate of the workspace.

## The request it accepts

Recorded from Rocket.Chat 8.9.1 (`crates/rustket-push-gateway/tests/fixtures/`):

```
POST <Push_gateway>/push/gcm/send   or   POST <Push_gateway>/push/apn/send   HTTP/1.1
Authorization: Bearer <workspace access token>   (empty on an unregistered server: "Bearer ")
Content-Type: application/json
Connection: close

{"token": "<push token>", "options": {"title": …, "text": …, "payload": {…}, "badge": …,
 "sound": …, "notId": …, "gcm": {"image": …, "style": …}, "apn": {…}, "uniqueId": …, …}}
```

`apn` requests also carry `options.topic` (the app's bundle id); a `gcm` request
says nothing about the app. Each token is a separate request. The server reads
the answer's status: 2xx is done; 406 deletes the token everywhere at once; 401
and 422 are logged and not retried; anything else is retried after 1, 2, 4, 8
and 16 minutes (a network error ends the chain).

With the default settings and no enterprise licence the body carries the
message text (up to 240 characters), the sender's names and the room's name
and id: the gateway sees message content.

## Routes

`P` is `/k/<path_secret>`; the server's setting is
`Push_gateway = http://<host>:<port>/k/<path_secret>`.

| Request | Answer |
|---|---|
| `POST P/push/gcm/send`, `POST P/push/apn/send` | the work below |
| `GET /healthz` | 200, body `ok` |
| a known path with another method | 405 |
| anything else, a wrong secret included | 404, empty body |

The secret is compared by SHA-256 digests, so the time taken does not tell how
much of a guess was right.

## Bounds

Named constants in `src/limits.rs`, each tested:

| Bound | Value | Beyond it |
|---|---|---|
| Request head | 16 KiB, 64 headers, within 10 s | 431; a head that does not arrive is closed without an answer |
| Body | `Content-Length` required (no chunked bodies), at most 256 KiB, within 10 s | 411; 413 before any of it is read; 408 |
| Whole handling of a request | 40 s | 503 |
| Push requests in work at once | 256 | 503 at once, the body not read |
| Open connections | 1024 | closed at once |
| Body shape | `{"token": <non-empty string ≤ 4096 bytes>, "options": <object>}` | 422 (not retried) |

Unknown fields anywhere are kept: a relayed request is forwarded as the exact
bytes received. The `Authorization` value is forwarded exactly as it came,
trailing white space included (`Bearer ` with an empty token stays so).

When `workspaces` is set and `options.uniqueId` is not one of them: 401, empty
body, nothing sent anywhere.

Each connection carries one request and is answered with `Connection: close`
(the server sends `Connection: close` too). The server is a small HTTP/1.1 parser
on `httparse` (`src/http.rs`), not hyper's server: hyper's `server` feature needs
the crate `httpdate`, which the workspace's lock file does not have. TLS, when
wanted, is a reverse proxy's job.

## Relaying

`POST <upstream>/push/<gcm|apn>/send` with the received body, `Content-Type:
application/json` and the received `Authorization` header (none if none came).
No other inbound header is forwarded, no redirect is followed. Connect timeout
5 s, whole request 20 s. The upstream's status goes back as it is, with its body
cut to 4 KiB (and its `Content-Type`). A network error, a timeout or an answer
that is not HTTP: 502, empty body.

The outbound clients ignore proxy settings from the environment
(`HTTP_PROXY` and the like): a gateway must not send tokens through a proxy it
happened to inherit.

## The decision

Every `apn` request is relayed (the sender for Apple comes with the iOS app; the
one place that decides is `decision::route`). For a `gcm` request a token is ours
exactly when our Firebase project accepts it. A cache keeps the answer per
token's SHA-256 (never the token), in memory, at most 100 000 entries (least
recently used out): `Ours` without expiry, `NotOurs` for 24 hours.

Firebase's error answers are classified by the `errorCode` of the
`error.details[]` entry whose `@type` ends in `FcmError`. "Not ours" codes:
`UNREGISTERED`, `SENDER_ID_MISMATCH` and, for the probe only, `INVALID_ARGUMENT`
(the probe's message is constant, so only the token can be wrong).

| Case | What happens | Answer |
|---|---|---|
| 1. No `[fcm]` table | relay | upstream's, unchanged |
| 2. Cached `NotOurs` | relay | upstream's, unchanged |
| 3. Cached `Ours` | send through Firebase | success 200; `UNREGISTERED` **406** and the entry leaves the cache; `SENDER_ID_MISMATCH` 503 and the entry leaves; `INVALID_ARGUMENT` 422; anything else 503 (`QUOTA_EXCEEDED`, `UNAVAILABLE`, `INTERNAL`, `THIRD_PARTY_AUTH_ERROR`, HTTP 401 or 403 without a code, an unreadable answer, a network error, a timeout, no access token); after an HTTP 401 the access token is dropped |
| 4. Not cached | a **probe**: `validate_only` with the constant message `{"token": …, "data": {"probe": "1"}}` | success: cache `Ours`, go on as in 3; a "not ours" code: cache `NotOurs`, relay, upstream's answer unchanged; anything else: relay, nothing cached, and an upstream **406 becomes 503** |

**The 406 rule.** 406 makes the server delete the token. The gateway answers
406 only (a) for a token cached `Ours` that Firebase reported `UNREGISTERED` on
a real send, or (b) by passing on an upstream 406 for a token known not to be
ours (cached `NotOurs`, just probed so, relay-only mode, or an `apn` request).
Nobody may delete a token on a guess; the server's retry meets a gateway that
knows more. In the code a `Reply` carries 406 only through
`decision::send_reply` and `decision::relay_reply`, which takes the reason for
the relay (`RelayBasis::Foreign` or `Unsure`) as a parameter; a table test runs
every combination of classification, upstream answer and Firebase outcome.

Two requests for the same unknown token at once may both probe; no lock is held
across a network call and the results agree.

## The Firebase message

`POST https://fcm.googleapis.com/v1/projects/<project_id>/messages:send`,
`Authorization: Bearer <access token>`:

```json
{"message": {"token": "…", "data": {…}, "android": {"priority": "HIGH"}}}
```

**Data only, no `notification` block**: the app draws the notification itself.
`data` values are strings, with the keys Rocket.Chat's own Firebase sender uses:

| `data` key | from | when |
|---|---|---|
| `ejson` | `options.payload` as compact JSON | `payload` is an object |
| `title` | `options.title` | a non-empty string |
| `message` | `options.text` | a non-empty string |
| `image` | `options.gcm.image` | a non-empty string |
| `style` | `options.gcm.style` | a non-empty string |
| `msgcnt` | `options.badge` in decimal | an integer other than 0 |
| `soundname` | `options.sound` | a non-empty string |
| `notId` | `options.notId` in decimal | an integer other than 0 |

Wrong types are skipped, never an error; nulls inside `payload` stay.

**Short form.** Firebase refuses data over 4096 bytes. When the bytes of all keys
and values pass 3072, or with `content = "id-only"`, the gateway sends
`ejson = {"host": …, "messageId": …, "notificationType": "message-id-only"}`
(`host` at most 2048 bytes and `messageId` at most 128, else left out), no
`title`, no `message`, and the other keys while they fit; the app then fetches
the text from its server (`push.get`). A test push (no `payload`) in the short
form carries only its `title`, cut to 256 bytes. If even `ejson` alone passed the
limit the answer would be 422. Lengths are tested before anything is copied.

**Access token.** A JWT signed with the service account's key (RS256, `kid` the
key's id, `scope` `https://www.googleapis.com/auth/firebase.messaging`, valid one
hour) is exchanged at `https://oauth2.googleapis.com/token`, whatever the key
file's `token_uri` says. The token is kept until 5 minutes before its end; one
refresh at a time (others wait for it); after a failed refresh the next attempt
comes no sooner than 5 s later, and callers in between get 503 at once.
Timeouts for Google: connect 5 s, whole request 15 s; answers read up to 64 KiB.

## Configuration

One TOML file; an unknown key is an error.

```toml
listen = "127.0.0.1:8787"          # required: an IP address and a port
path_secret = "…"                  # required: at least 32 characters of A-Z a-z 0-9 _ -
# path_secret_file = "/run/secrets/path"   # instead of path_secret (trimmed)
upstream = "https://gateway.rocket.chat"   # optional, this default
# workspaces = ["<uniqueId>"]      # optional: only these Rocket.Chat workspace ids

[fcm]                              # optional: without it the gateway only relays
service_account = "/run/secrets/fcm.json"  # Google's service-account JSON, at most 64 KiB
# content = "full"                 # "full" (default) or "id-only"
```

- URLs (`upstream`; `[fcm] token_url` and `api_base`, which exist for tests):
  `https`, or `http` to a loopback host; no user name, query or fragment; a
  trailing slash is dropped.
- The key file needs `client_email`, `private_key` (PEM, PKCS#8, RSA),
  `private_key_id` and `project_id` (`[a-z0-9-]{4,40}`); other fields are
  ignored. It is read and the key parsed once at start: a bad key stops the start.
- Error texts name the key and the rule, never a value of the secret, the key
  file or the key; the configuration types print `<redacted>` for them.

## Logs and storage

`tracing` to stderr; the level from `RUSTKET_PUSH_GATEWAY_LOG` (default `info`).

- At start: the listen address, the upstream's host, whether Firebase is
  configured and its `project_id`.
- Per request at `debug`: the service, the route taken (`relay`, `probe+fcm`,
  `fcm`, `probe+relay`, `probe+relay-unsure`, `refused`), the first 8 hex digits
  of the token's SHA-256, the status answered and the time taken.
- At `warn`: failures by kind (upstream unreachable, a Firebase error code, the
  token refresh failed) with the same short hash and no text from the other side.
- Never, at any level: a push token, the `Authorization` header, the access
  token, the JWT, the private key, the path secret or the request path, a title,
  a text or a payload, a user, room or message id, a body of a request or an
  answer. A test captures every line at `trace` over every route and checks it.

Nothing is stored on disk. The token cache is in memory, keyed by hash, and is
empty after a restart (the first push of each token probes again).

## Running it

```sh
rustket-push-gateway --check /etc/rustket-push-gateway.toml   # validates all, prints "ok"
rustket-push-gateway /etc/rustket-push-gateway.toml           # serves until SIGTERM or Ctrl-C
```

Exit codes: 0 after a clean stop, 2 for a usage or configuration error, 1 when it
cannot start. On a stop it no longer accepts connections and lets requests in
flight end for at most 10 s.

On the Rocket.Chat server (Administration, Push):

- `Push_gateway` = `http://<gateway host>:<port>/k/<path_secret>`, with
  `Push_enable_gateway` on.
- Gateway mode needs the workspace registered with Rocket.Chat Cloud and its
  terms accepted: the server uses a gateway only with `Register_Server` and
  `Cloud_Service_Agree_PrivacyTerms` on, and only a registered workspace sends
  its access token in `Authorization` (otherwise `Bearer ` with an empty token),
  which Rocket.Chat's gateway needs for the official apps.
- Rocket.Chat reads these settings when `Push_enable` is switched off and on, or
  at a restart.

Roll-out in two steps: first relay-only (no `[fcm]` table): the official apps'
pushes must keep arriving exactly as before. Then add the Firebase key.

Trying it on the dev server: `dev/setup-push-gateway.sh <gateway URL>` switches
the dev server to gateway mode, `dev/setup-push-gateway.sh --off` restores it.

## Failure behaviour

| Situation | Answer | The server |
|---|---|---|
| Upstream unreachable, timed out, not HTTP | 502 | retries |
| Firebase or the token endpoint failing for a token known ours | 503 | retries |
| Probe failed, upstream answered 406 | 503 | retries; the token is not deleted |
| Too many requests at once, handling over 40 s | 503 | retries |
| Bad body | 422 | does not retry |
| Foreign workspace | 401 | does not retry |

## Not built yet

- The Apple sender (iOS app): `apn` is relayed for now.
- A container image and a service unit file.
- Persistence of the token cache.
- Metrics.
