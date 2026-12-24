Open local HTTP pages through blindrelay

Add an optional in-process HTTP bridge, a browser shell and a service worker. Keep the existing protocol and API versions.

- Read docs/protocol.md first. Reserve /.blindrelay/http inside existing request/response calls, separate from /.blindrelay/ping. Use matching Rust and TypeScript JSON bodies for method, local path with query, header pairs, base64 bytes and response status, headers and bytes. Keep pairing, encryption, calls, events and old peers working.
- Add the optional bridge feature to blindrelay. Adapt Handler::request to an in-process HTTP handler with the authenticated DeviceInfo. Open no inbound port. Test two devices with different permissions, exact method, query, content type, repeated allowed headers, status and binary bodies in both directions. Reject absolute and authority-bearing targets and spoofed routing or device identity headers. Never fetch a supplied address or follow redirects in Rust. Reject external redirects in the browser. Assert zero requests at a separate HTTP sentinel server.
- Enforce the 16 MiB limit on the complete serialized JSON message including base64 and envelope overhead. Test both directions at the boundary and just over it, with explicit errors and no silent disconnect. Keep the library usable without bridge.
- Build a small shell using pair, connect and DeviceSession. Accept codes locally, never in URLs, persistent storage or logs. Store the device key and paired computer records in origin-scoped IndexedDB. Show saved computers and allow selection. Provide replaceable English defaults.
- Route navigation, relative and root paths, queries, forms, local redirects, HTML, CSS, scripts and images through the selected encrypted session. Separate shell assets and relay connections from application paths. Bind open pages to their computer across selection changes. Fail closed during disconnects and service worker restarts, with no application requests reaching the shell HTTP server.
- Show connection loss and reconnect automatically with the saved key. Allow reads to resume. Never silently retry a submitted form with an unknown outcome. Explain that it may have succeeded. On confirmed revoked, stop reconnecting that session and offer pairing again. Do not report an unknown failure as revocation.
- Add a runnable Rust example with two linked pages, an image, a form, local redirect, pairing and revocation. Add a focused real Chromium test using temporary profiles, local ports, the actual relay, built shell and two example instances. Verify selection and isolation, navigation, resource contents, form results, saved keys and computers after profile restart, isolation on another origin, default and overridden text. Force a disconnect and recovery, then drop the response after form processing and assert one handler invocation and the unknown-result message. Verify active revocation stops retries, unknown refusal stays distinct, and stopping and restarting the worker never leaks application requests to the shell server.
- Add a separate synthetic privacy test. Capture service HTTP requests, daemon and device WebSocket traffic in both directions, and logs. Assert capture coverage and successful delivery at the intended endpoints. Scan for page and form markers, pairing code, pairing secret and both private keys as raw bytes and applicable text encodings including hex, base64, base64url and URL encoding. Exclude only the public daemon registration key from secret expectations. Keep the relay free of payload storage and logging.
- Keep compatibility.rs and the existing echo interop test passing. Extend interop.test.ts with real Rust–TypeScript HTTP exchange. Add npm scripts build:bridge and test:bridge. The latter prepares the required local binaries and shell, sets BLINDRELAY_ECHO and the bridge example path, then runs the single requested Vitest file under web. Ensure browser dependencies are available in CI and missing prerequisites fail the focused checks instead of skipping them.
- Update README with tested shell build and example commands, phone pairing over HTTPS, revocation, systemd and Caddy examples with WebSocket forwarding and two separate fictional product hosts using repeated --app. Explain shared origin storage and trusted pages. Use the documented local launch steps in the browser fixture. Add a focused documentation test for these instructions, the protocol description and changelog coverage of new or changed public functions. Document message shape, size accounting, header and target restrictions, redirects and retry rules in docs/protocol.md. Use simple English, fictional examples and no private data or product rules. No streaming, arbitrary tunnels, application WebSockets, package publication or live deployment.
- «you check» [open: file web/test/bridge-privacy.test.ts] [check: person, pairing secret and private key exposure] Review the synthetic traffic and log checks for exposure of the pairing secret, code or private keys, including encoded forms. Confirm that the public registration key exception cannot hide a secret.

## Files

- `Cargo.toml`
- `Cargo.lock`
- `crates/blindrelay/Cargo.toml`
- `crates/blindrelay/src/lib.rs`
- `crates/blindrelay/src/bridge.rs`
- `crates/blindrelay/src/channel.rs`
- `crates/blindrelay/src/session.rs`
- `crates/blindrelay/examples/bridge.rs`
- `crates/blindrelay/tests/bridge.rs`
- `crates/blindrelay/tests/compatibility.rs`
- `package.json`
- `package-lock.json`
- `web/tsconfig.json`
- `web/tsconfig.build.json`
- `web/src/index.ts`
- `web/src/client.ts`
- `web/src/session.ts`
- `web/src/bridge.ts`
- `web/src/shell.ts`
- `web/src/storage.ts`
- `web/src/service-worker.ts`
- `web/shell/index.html`
- `web/shell/style.css`
- `web/scripts/build-bridge.mjs`
- `web/scripts/test-bridge.mjs`
- `web/test/bridge-fixture.ts`
- `web/test/bridge-browser.test.ts`
- `web/test/bridge-privacy.test.ts`
- `web/test/bridge-docs.test.ts`
- `web/test/interop.test.ts`
- `.github/workflows/ci.yml`
- `README.md`
- `docs/protocol.md`
- `CHANGELOG.md`