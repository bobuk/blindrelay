Сквозной тест не находит echo, если папка сборки cargo не target/

Failure: `web/test/interop.test.ts` is red when `CARGO_TARGET_DIR` is set. `cargo build -p blindrelay --example echo --features server` then puts the binary in `$CARGO_TARGET_DIR/debug/examples/echo`, but line 16 does `spawn(resolve(root, echo))` with `BLINDRELAY_ECHO=target/debug/examples/echo`, so it looks only in `<repository>/target`. Seen in the land check of r500#01 (Run 1398): the build is green, then `spawn .../target/debug/examples/echo ENOENT`, and the test waits 30 s and ends with a time-out. The check environment always sets `CARGO_TARGET_DIR`, so every Ticket of this Repository is red.

Criteria:
1. Put the path rule in a small helper, for example `web/test/echo-path.ts`. An absolute path stays as it is. A relative path that starts with `target/` is resolved in `CARGO_TARGET_DIR` when that variable is set and not empty; a relative `CARGO_TARGET_DIR` is resolved from the repository root. Every other relative path, and `target/...` without the variable, is resolved from the repository root as now.
2. `interop.test.ts` uses the helper. The value `BLINDRELAY_ECHO=target/debug/examples/echo` stays valid in CI and in the check lines; do not change them.
3. When the binary cannot start, the interop test fails at once with an error that names the path. It does not wait for the 30 s time-out and leaves no unhandled error. It must not skip when `BLINDRELAY_ECHO` is set.
4. Update the comment at the top of `interop.test.ts`.

Narrow test: a new `web/test/echo-path.test.ts` for the cases of point 1. Then run the real interop test with `CARGO_TARGET_DIR` set to a folder outside the repository.

The slot may have no node_modules: run `npm ci --no-audit --no-fund` first. Do not change the protocol, the library code or the relay. The repository is public: put no private paths or product names in the code or comments.