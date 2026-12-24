# Security

Please report a security problem privately: open a
[security advisory](https://github.com/bobuk/blindrelay/security/advisories/new) in this repository.
Do not open a public issue for it.

The code uses ready implementations of the cryptography ([snow](https://crates.io/crates/snow),
[x25519-dalek](https://crates.io/crates/x25519-dalek), [@noble](https://paulmillr.com/noble/)). The
handshake of the browser package (`web/src/handshake.ts`, `web/src/state.ts`) is written here on top of
`@noble`. Neither it nor the rest of this project has had an outside audit.
