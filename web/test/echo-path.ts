// Finds and starts the `echo` example of the Rust side for the interop test.
import { spawn, type ChildProcessByStdio } from 'node:child_process';
import { resolve } from 'node:path';
import { createInterface } from 'node:readline';
import type { Readable, Writable } from 'node:stream';

export type Echo = ChildProcessByStdio<Writable, Readable, null>;

/** The absolute path of the binary. Cargo puts its `target/` in `CARGO_TARGET_DIR` when that is set,
 * so a path that starts with `target/` follows it. Other relative paths start at the repository root. */
export function echoPath(path: string, root: string, targetDir = process.env.CARGO_TARGET_DIR): string {
  if (targetDir && path.startsWith('target/')) return resolve(root, targetDir, path.slice('target/'.length));
  return resolve(root, path);
}

/** Starts the binary and waits for its first line. Rejects at once, with the path, when it cannot
 * start or ends before that line. */
export function startEcho(path: string): Promise<{ child: Echo; first: string }> {
  return new Promise((ok, fail) => {
    const failed = (cause: unknown) => fail(new Error(`cannot start ${path}: ${String(cause)}`, { cause }));
    try {
      const child = spawn(path, [], { stdio: ['pipe', 'pipe', 'inherit'] });
      child.on('error', failed);
      child.once('close', (code, signal) => failed(`it ended before its first line (${signal ?? code})`));
      createInterface({ input: child.stdout }).once('line', (first) => ok({ child, first }));
    } catch (e) {
      failed(e); // Some errors of the system are thrown, not sent as an event.
    }
  });
}
