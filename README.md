# blindrelay

An end-to-end encrypted relay between a program on a computer and its pages on a phone or in a
browser. The program opens no port, there are no accounts, and the relay cannot read what it
forwards.

```
 program ──(outgoing WebSocket)──▶ relay ◀──(WebSocket)── phone or browser
    └───────────── Noise IK, keys only at the two ends ─────────────┘
```

- **Pairing by a QR code.** The code has the program's key and a one-time secret. It works once and
  for ten minutes. The secret never reaches the relay.
- **Calls and events.** A device calls the program (`method`, `path`, JSON body) and follows a
  numbered stream of events, which goes on from the last one it saw after a break.
- **Devices.** The program keeps the list of paired devices and can revoke any of them; its live
  sessions end at once.
- **One relay for many products.** Each product has its own keys, its own prefix of the pairing
  code and its own host name for its pages.

| Part | What it is |
| --- | --- |
| `crates/blindrelay` | the Rust library: the program's side and a device's side; features `server` and `push` (Web Push) |
| `crates/blindrelay-server` | `blindrelay`, the relay server |
| `web` | the npm package for browsers |

It is young (0.1): the protocol is in daily use, the Rust and TypeScript interfaces may still change.

## Try it

```sh
cargo run --example echo --features server
```

It starts a relay and a small program on this computer and prints a pairing code. Every line you
type goes to the connected devices.

## In a program

```toml
blindrelay = { git = "https://github.com/bobuk/blindrelay" }
```

Implement `Handler` (calls and events) and `DeviceStore` (devices and offers, on disk), then:

```rust
let daemon = blindrelay::daemon::spawn(DaemonConfig {
    relay: blindrelay::relay_url("relay.example"),
    prefix: "notes1".into(),
    name: "My computer".into(),
    keys,                 // KeyPair::generate() once, then keep the private key
    handler,
    devices,
});
let offer = daemon.offer(None);   // offer.code is the text of the QR code
```

`offer.id` comes back in `DeviceStore::add` when a device pairs with it: keep there what that
device may open. The name and the kind of a device are its own words, so never decide by them.

## In a browser

```sh
npm install github:bobuk/blindrelay
```

```ts
import { connect, generateKeyPair, pair } from 'blindrelay';

const key = generateKeyPair();   // keep it, for example in IndexedDB
const paired = await pair(code, key, { prefix: 'notes1', name: 'My phone' });
const session = await connect(paired.relay, daemonKey, key);   // the bytes of paired.daemon
const { status, body } = await session.request('GET', '/notes');
session.onEvent = (e) => console.log(e.seq, e.data);
session.subscribe(0);
```

## Your own relay

```sh
cargo install --git https://github.com/bobuk/blindrelay blindrelay-server
blindrelay --listen 127.0.0.1:7373 --behind-proxy \
  --app notes.example=/srv/notes --site relay.example=/srv/site
```

Put a TLS proxy (Caddy, nginx) in front: it must pass WebSockets and the `Host` header and add
`X-Forwarded-For`. Without a proxy leave `--behind-proxy` off.

`--app` is for a single-page app (an unknown path gets its `index.html`), `--site` for plain files.
Give every product its own host name: a browser keeps keys per host, so pages of two products on
one host could read each other's.

The relay stores nothing. Anyone who knows its address can use it for a program of theirs; the
limits are in `blindrelay --help`.

## What it protects from, and what it does not

The relay and the network between see which program and which device talk, when and how much, and
nothing of the content. A changed, repeated or reordered message ends the session.

It does not protect from the server that gives the **page**. Who can change the page can take what
the page sees. If you do not trust the relay's operator, serve the pages from a place you do trust.

More in [docs/protocol.md](docs/protocol.md). To report a problem: [SECURITY.md](SECURITY.md).

## License

MIT
