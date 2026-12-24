// Finds and starts the programs of the Rust side for the tests: the `echo` and `bridge` examples and
// the relay server.
import { spawn, type ChildProcessByStdio } from 'node:child_process';
import { resolve } from 'node:path';
import { createInterface } from 'node:readline';
import type { Readable, Writable } from 'node:stream';

export type Echo = ChildProcessByStdio<Writable, Readable, Readable>;

export interface Start {
  args?: string[];
  env?: NodeJS.ProcessEnv;
  /** Every line of its output, the first one too. */
  line?: (line: string) => void;
  /** What it writes to stderr, which goes to the stderr of the test otherwise. */
  log?: (text: string) => void;
}

/** The absolute path of the binary. Cargo puts its `target/` in `CARGO_TARGET_DIR` when that is set,
 * so a path that starts with `target/` follows it. Other relative paths start at the repository root. */
export function echoPath(path: string, root: string, targetDir = process.env.CARGO_TARGET_DIR): string {
  if (targetDir && path.startsWith('target/')) return resolve(root, targetDir, path.slice('target/'.length));
  return resolve(root, path);
}

/** Starts the binary and waits for its first line. Rejects at once, with the path, when it cannot
 * start or ends before that line. */
export function startEcho(path: string, { args = [], env, line, log }: Start = {}): Promise<{ child: Echo; first: string }> {
  return new Promise((ok, fail) => {
    const failed = (cause: unknown) => fail(new Error(`cannot start ${path}: ${String(cause)}`, { cause }));
    try {
      const child = spawn(path, args, { stdio: ['pipe', 'pipe', 'pipe'], env: { ...process.env, ...env } });
      child.stderr.on('data', (d: Buffer) => (log ? log(d.toString()) : process.stderr.write(d)));
      child.on('error', failed);
      child.once('close', (code, signal) => failed(`it ended before its first line (${signal ?? code})`));
      const lines = createInterface({ input: child.stdout });
      if (line) lines.on('line', line);
      lines.once('line', (first) => ok({ child, first }));
    } catch (e) {
      failed(e); // Some errors of the system are thrown, not sent as an event.
    }
  });
}
