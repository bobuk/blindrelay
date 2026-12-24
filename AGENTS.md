# blindrelay

An end-to-end encrypted relay used by several products (CM, folio, spruce). Read `docs/protocol.md`
before you change what goes over the wire.

- The wire must stay compatible: devices that are already paired keep working. A new message needs a new
  API version and a test with an old peer (`tests/compatibility.rs`).
- Nothing of one product goes in here: no product's names, paths, texts or rules.
- No cryptography of our own: `snow`, `x25519-dalek`, `@noble`.
- The relay never logs or stores what it forwards; a pairing code never goes into a log.
- The Rust and the TypeScript side change together; `web/test/interop.test.ts` runs them together.
- Checks: `cargo fmt --all --check`, `cargo clippy --workspace --all-targets --all-features -- -D warnings`,
  `cargo test --workspace --all-features`, `npm run check`, `npm test`.
- The repository is public: no private names, addresses or data. Every new or changed public function gets
  its line in `CHANGELOG.md`. Write in simple English.
