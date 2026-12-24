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
- **Ordinary pages.** A program that already has local HTTP pages can show them on a phone as they
  are: HTML, forms, images. See [Pages of your program](#pages-of-your-program).
- **One relay for many products.** Each product has its own keys, its own prefix of the pairing
  code and its own host name for its pages.

| Part | What it is |
| --- | --- |
| `crates/blindrelay` | the Rust library: the program's side and a device's side; features `server`, `bridge` (HTTP pages) and `push` (Web Push) |
| `crates/blindrelay-server` | `blindrelay`, the relay server |
| `web` | the npm package for browsers, and the shell for the pages of a program |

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

## Pages of your program

With the feature `bridge` a phone or a browser opens the ordinary HTTP pages of your program. The
program gets each request in its own process, with the paired device it came from; it opens no port.
The browser side is a **shell**: a folder of static files with a small page and a service worker. The
person pairs in the shell, chooses a computer, and sees its pages in a frame.

### Try it on this computer

You need Rust and Node.js 24. Run each `cargo` command in its own terminal, from this repository:

```sh
npm ci
npm run build:bridge
cargo run -p blindrelay-server -- --listen 127.0.0.1:7373 --app 127.0.0.1=dist/bridge
cargo run -p blindrelay --example bridge --features bridge,server -- ws://127.0.0.1:7373 --name "My computer"
```

The example prints a line with a pairing code. Open <http://127.0.0.1:7373/>, paste the code and press
**Pair**. In the terminal of the example, type `pair` for one more code, `devices` for the list of
devices, and `revoke <id>` to remove one: its pages close at once, and the shell offers to pair again.

`npm run test:bridge` runs these steps in a real browser. It needs Chromium once:
`npx playwright-core install --with-deps chromium-headless-shell`.

### In your program

```toml
blindrelay = { git = "https://github.com/bobuk/blindrelay", features = ["bridge"] }
```

```rust
use blindrelay::bridge::{Bridge, HttpHandler, http};

impl HttpHandler for Pages {
    fn request(&self, device: DeviceInfo, request: http::Request<Vec<u8>>)
        -> BoxFuture<'static, http::Response<Vec<u8>>> {
        // `device` is the paired device, proved by its key. Decide by `device.id` what it may do.
    }
}

let handler = Arc::new(Bridge::new(pages));            // or Bridge::with_api(pages, handler)
```

Give `handler` to `daemon::spawn`. A router that takes `http` types, such as the one of axum, can
answer in its place with no socket. The whole example is
[`crates/blindrelay/examples/bridge.rs`](crates/blindrelay/examples/bridge.rs).

What works: links, relative and root paths, queries, forms, redirects inside the program, HTML, CSS,
scripts, images and `fetch`. What does not: answers in parts (streams), WebSockets, cookies, frames and
workers of the page's own, and anything over 16 MiB with its encoding. A redirect to another address is
refused.

### Your words and your prefix

Write a `bridge.json`. `prefix` is the prefix of your pairing codes; `texts` replaces any of the words
in [`web/src/texts.ts`](web/src/texts.ts), which are in English:

```json
{ "prefix": "notes1", "texts": { "title": "My notes", "lost": "No connection. Trying again…" } }
```

```sh
npm run build:bridge -- --config bridge.json --out dist/notes
```

### On a phone

A phone opens the shell only over HTTPS, so put it on a relay with a TLS proxy (the next part) and
start the program with the address of that relay. Then:

1. Open `https://notes.example/` on the phone.
2. Show the pairing code on the computer as a QR code and copy its text with the camera of the phone,
   or send the text to yourself in a way you trust.
3. Paste it into the shell and press **Pair**. The code works once and for ten minutes.

Never put a code into a link: an address stays in the history and in logs.

### A lost connection

The shell says that the connection is lost and comes back by itself with the saved key. Pages that were
loading go on. A form is different: when the connection breaks after it was sent, nobody knows whether
the program got it, so the shell says that it may have succeeded and does not send it again.

To take a device away, call `DaemonHandle::revoke` with its id. The shell then stops and offers to pair
again. When a connection is refused for a reason it does not know, it says so and goes on trying.

### Who can see what

All pages of one origin share one storage in the browser. The key of the device, the list of computers
and the pages of **every** paired computer are in the origin of the shell, so a script on a page of one
computer can read the key and what the others keep. Therefore:

- pair only computers whose pages you trust, and do not show pages of strangers through the bridge;
- give every product its own host name, as below;
- the shell comes from the server, and who can change it can read everything: use a server you trust.

## Your own relay

```sh
cargo install --git https://github.com/bobuk/blindrelay blindrelay-server
blindrelay --listen 127.0.0.1:7373 --behind-proxy \
  --app notes.example=/srv/notes --site relay.example=/srv/site
```

For example, two products with a shell each, `/etc/systemd/system/blindrelay.service`:

```ini
[Unit]
Description=blindrelay
After=network-online.target
Wants=network-online.target

[Service]
ExecStart=/usr/local/bin/blindrelay --listen 127.0.0.1:7373 --behind-proxy \
  --app notes.example=/srv/blindrelay/notes \
  --app tasks.example=/srv/blindrelay/tasks
DynamicUser=yes
ProtectSystem=strict
ProtectHome=yes
NoNewPrivileges=yes
Restart=always

[Install]
WantedBy=multi-user.target
```

and `/etc/caddy/Caddyfile`:

```caddyfile
notes.example, tasks.example {
	header ?Content-Security-Policy "frame-ancestors 'self'"
	reverse_proxy 127.0.0.1:7373
}
```

Caddy gets the certificates, and `reverse_proxy` passes WebSockets, the `Host` header and
`X-Forwarded-For` with no more settings. In a program of the first product the relay is
`blindrelay::relay_url("notes.example")`.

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
