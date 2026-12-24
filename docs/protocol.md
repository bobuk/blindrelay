# The protocol, version 1

Names: a **daemon** is the program on a computer, a **device** is a phone or a browser. Numbers are
big-endian. Every WebSocket message is binary.

## Ids

- Both sides have a static X25519 key.
- Daemon id: the first 16 bytes of SHA-256 of its public key, in hex. The relay routes by it.
- Device id: the first 8 bytes of SHA-256 of its public key, in hex. Only the daemon sees it.

## Pairing code

`<prefix>:` and URL-safe base64 with no padding of: daemon key (32) | offer id (8) | secret (32) |
relay URL (UTF-8, the rest). White space is ignored. The prefix names the product.

## Daemon and relay: `/v1/daemon`

One message is one frame: a tag byte and its body.

| Tag | Frame | Body |
| --- | --- | --- |
| 1 | Challenge (relay) | ephemeral key (32), nonce (32) |
| 2 | Register (daemon) | daemon key (32), MAC (32) |
| 3 | Registered (relay) | daemon id in hex |
| 4 | Open (relay) | channel (4) |
| 5 | Data (both) | channel (4), bytes |
| 6 | Close (both) | channel (4) |

The MAC is HMAC-SHA256, its key is X25519 of the ephemeral key and the daemon's key, over
`cm-relay-register-v1` | nonce | daemon key. So nobody can take the id of a daemon without its private
key. A second registration of the same daemon replaces the first one.

## Device and relay: `/v1/device/<daemon id>`

Each connection is one channel of the daemon. The relay passes messages as they are. It answers 404 when
the daemon is not connected or has no free channel, and 429 over the limit of new connections.

## Handshake

The device's first message is a kind byte and a Noise message; the daemon answers with one Noise
message.

| Kind | Pattern |
| --- | --- |
| `P` (pairing) | `Noise_IKpsk2_25519_ChaChaPoly_BLAKE2s`, the PSK is the secret of the code |
| `S` (session) | `Noise_IK_25519_ChaChaPoly_BLAKE2s` |

The payloads are JSON. The device sends `ts` (Unix seconds) and a random `nonce`; to pair also `offer`
(the id in hex), `name` and `kind`. The daemon refuses a `ts` more than 120 seconds away, a nonce it has
seen, a used or old offer, and in `S` a key it does not know or has revoked. It answers with `api`.

## Session

A message is JSON, cut into chunks of at most 65518 bytes. Each chunk is one Noise message that begins
with a flag: 1 when more follows, 0 for the last. A whole message is at most 16 MiB.

From the device:

- `{"t":"hello","api":2}` first, always; a pairing is complete only now;
- `{"t":"request","id":1,"method":"GET","path":"/x","body":…}`;
- `{"t":"subscribe","after":0}`: the events after this number, then the new ones;
- `{"t":"resubscribe","after":5,"id":2}` (API 2): the same in place of the stream of this session.

From the daemon:

- `{"t":"welcome","api":2,"device":"<id>","name":"…"}`;
- `{"t":"response","id":1,"status":200,"body":…}`, in any order;
- `{"t":"event","seq":6,"data":…}`;
- `{"t":"subscribed","id":2}` (API 2): events after it are of the new stream;
- `{"t":"revoked"}` and `{"t":"refused","reason":"…"}`: the session ends.

A message over 16 MiB is not sent. A response over it goes out as status 413 with the body
`{"rule":"relay.too_large"}`, and the session goes on; a daemon that gets a longer message answers
`refused` and ends the session. The relay ends a channel over its message rate, so a side that sends a
long message pauses between groups of chunks.

Both sides use the lower of the two `api` numbers. The path `/.blindrelay/ping` is answered by the
library itself; a browser, which cannot send a WebSocket Ping, asks it to learn that the way still works.

## HTTP requests: `/.blindrelay/http`

A program may answer ordinary HTTP requests inside the calls above. This adds no message and needs no
new API version: it is a `request` with the method `POST` and this path, and an old daemon answers it as
any path it does not know. `/.blindrelay/ping` stays apart. The body of the call:

```json
{"method":"POST","path":"/notes?page=2","headers":[["content-type","text/plain"]],"body":"aGk="}
```

The body of the `response` when its own status is 200:

```json
{"status":303,"headers":[["location","/notes"]],"body":""}
```

- `body` is standard base64 with padding. `headers` are pairs in order, and a name may repeat. A
  character of a value is one byte (Latin-1). A field that is not listed here is refused.
- `status` is from 200 to 599.
- There are no streams, tunnels or WebSockets: one whole request, one whole answer.

### Size

The limit of 16 MiB (16777216 bytes) counts the whole JSON text of a message: the envelope, the
headers and the base64, which makes a body a third longer. So a body has room for about 12 MiB. A
request over the limit fails on the device and is not sent; a response over it is the 413 above.

### Target and method

`path` is a path of the program with its query and arrives exactly as it was sent. It begins with one
`/` and has only visible ASCII. An address (`http://…`), an authority (`//host`, `host:port`), `*`, a
backslash, a fragment and any path under `/.blindrelay` are refused. So are the methods `CONNECT` and
`TRACE`. The daemon gives the request to a handler in its own process; it never opens a connection for
it.

### Headers

The device is known by the key of its session, never by a header. A request with one of these is
refused:

- of one connection: `connection`, `keep-alive`, `proxy-authenticate`, `proxy-authorization`,
  `proxy-connection`, `te`, `trailer`, `transfer-encoding`, `upgrade`;
- that name another host, client, method or path: `client-ip`, `content-length`, `cookie`, `expect`,
  `forwarded`, `host`, `remote-user`, `true-client-ip`, `via`, `x-client-ip`, `x-cluster-client-ip`,
  `x-http-method`, `x-http-method-override`, `x-method-override`, `x-real-ip`, `x-remote-user`,
  `x-rewrite-url`, and every name that begins with `cf-connecting-`, `x-blindrelay-`, `x-device-`,
  `x-forwarded-` or `x-original-`.

From a response the daemon drops the headers of one connection, `content-length` and `set-cookie`:
the pages of all computers share one origin in the browser, so they have no cookies.

### Errors

A call that the program did not get has another status than 200 and the body `{"rule":"…"}`:

| Status | Rule | Why |
| --- | --- | --- |
| 400 | `bridge.body` | the body of the call has another shape |
| 400 | `bridge.http_method` | a method that is refused or is not one |
| 400 | `bridge.target` | the path is not a path of the program |
| 400 | `bridge.header` | a header that is refused or is not one |
| 404 | `bridge.no_such_call` | another path, and the program has only pages |
| 405 | `bridge.call_method` | the call is not `POST` |
| 413 | `relay.too_large` | the program answered, and the answer is over the limit |
| 502 | `bridge.status` | the program answered with a status out of the range |

### Redirects

The daemon never follows a redirect; it sends it back as it is. The device follows one only when its
`location` is a path (`/a`, `a`, `?b`), at most 20 in a row. It refuses any address with a scheme or a
host, even the program's own. 303, and 301 or 302 after `POST`, become `GET` with no body; 307 and 308
send the same request to the new path.

### After a break

A device may send `GET` and `HEAD` again when the connection broke before the answer. Any other
request that went out and got no answer may have been handled: the device says so and never sends it
again by itself. A request that did not go out yet may wait for the connection.

`revoked` in a live session is the only sign of a revocation. A daemon ends the handshake of a key it
does not know or has revoked with no reason, so a device must not call that a revocation; it may try
again later.

### The shell

The shell of this repository (`web/shell`) keeps these rules for browsers. Its own files are under
`/.blindrelay/`, with `/.blindrelay-sw.js` for the service worker; every other path of its origin
belongs to the program and is never asked from the server. What a service worker does not see is closed
for the pages by a `Content-Security-Policy`: workers, frames and WebSockets of the page. One gap is
left: a sandboxed frame with its whole text in `srcdoc`, so pages must not use one.
