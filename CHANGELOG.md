# Changelog

## 0.1.0 (2026-12-24)

The first version. The code comes from the relay of CM, made general:

- each product has its own prefix of the pairing code, and the code of another product is refused;
- the kind of a device is any word, and a daemon learns which offer a device came with;
- one server gives the pages of several products, each on its own host name;
- behind a proxy the limit of connections counts the real address of a client, not the proxy's;
- a check of the way to the daemon is answered by the library, not by the product.

Ordinary HTTP pages of a program through the relay. The wire and the API versions are the same.

Rust, with the new feature `bridge`:

- `bridge::Bridge` is a `Handler` for the calls to `/.blindrelay/http`: `Bridge::new` for pages only,
  `Bridge::with_api` for pages next to the calls and events of another handler;
- `bridge::HttpHandler` answers a request in the program's own process: `HttpHandler::request` gets
  the paired device and an `http::Request`; the crate `http` is there as `bridge::http`;
- `bridge::HttpRequest` and `bridge::HttpResponse` are the JSON bodies.

Rust, always:

- `MAX_MESSAGE` is the limit of a message, 16 MiB, and `HTTP_PATH` the path of the bridge;
- `Error::TooLarge` is new. `Session::seal` returns it before it encrypts anything, and
  `DeviceSession::request` and `DeviceSession::request_with_timeout` do not send such a call;
- a response over the limit reaches the device as status 413 with `relay.too_large`; before, it ended
  the session;
- a device sends a long message in groups with pauses, so the relay does not end it for its rate.

Browser:

- `httpRequest` sends one HTTP request, `followRedirects` follows its redirects inside the program and
  `localRedirect` says where one leads; `BridgeError` says what became of a request that failed. The
  types are `HttpRequest` and `HttpResponse`, the path is `HTTP_PATH`;
- `DeviceSession.keepAlive` checks the way to the daemon with no stream of events, and
  `DeviceSession.refused` has the reason of a refusal;
- `DeviceSession.request` fails with `relay.too_large` for a call over 16 MiB and does not send it; a
  long message goes out in groups with pauses;
- a shell for the pages of a program, built by `npm run build:bridge`, and `npm run test:bridge` for the
  checks with the real programs and Chromium.
