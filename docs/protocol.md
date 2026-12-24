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

Both sides use the lower of the two `api` numbers. The path `/.blindrelay/ping` is answered by the
library itself; a browser, which cannot send a WebSocket Ping, asks it to learn that the way still works.
