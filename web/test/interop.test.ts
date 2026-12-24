// The browser package against the real Rust relay and daemon: `cargo build -p blindrelay --example echo
// --features server` first, then BLINDRELAY_ECHO=target/debug/examples/echo npm test. The same value
// works when CARGO_TARGET_DIR is set: `target/` then means that folder. Without BLINDRELAY_ECHO the
// test is skipped; with it, a binary that cannot start is a failure.
import { resolve } from 'node:path';
import { afterAll, describe, expect, it, vi } from 'vitest';
import { hexToBytes } from '@noble/hashes/utils.js';
import { CHECK_MS, HEARTBEAT_MS, connect, pair } from '../src/client.js';
import { generateKeyPair } from '../src/crypto.js';
import type { ApiEvent } from '../src/messages.js';
import { echoPath, startEcho, type Echo } from './echo-path.js';

const echo = process.env.BLINDRELAY_ECHO;
const root = resolve(import.meta.dirname, '../..');

describe.skipIf(!echo)('with the Rust relay and daemon', () => {
  let child: Echo | undefined;
  afterAll(() => child?.stdin.end());

  it('pairs once, calls, follows events, and ends a session on a silent path', async () => {
    const started = await startEcho(echoPath(echo!, root));
    child = started.child;
    const { code } = JSON.parse(started.first) as { code: string };
    const key = generateKeyPair();
    const me = { prefix: 'echo1', name: 'vitest', kind: 'browser' };
    const paired = await pair(code, key, me);
    expect(paired.deviceId).toMatch(/^[0-9a-f]{16}$/);
    await expect(pair(code, generateKeyPair(), me)).rejects.toThrow();

    const s = await connect(paired.relay, hexToBytes(paired.daemon), key);
    expect(s.daemonName).toBe('Echo');
    const big = 'я'.repeat(100_000);
    const r = await s.request('POST', '/notes', { big });
    expect(r).toEqual({
      status: 200,
      body: { device: 'vitest', kind: 'browser', method: 'POST', path: '/notes', body: { big } },
    });

    const event = new Promise<ApiEvent>((ok) => {
      s.onEvent = ok;
    });
    s.subscribe(0);
    child.stdin.write('hello\n');
    expect(await event).toEqual({ seq: 1, data: { text: 'hello' } });
    s.close();

    // No reply comes while the clock jumps: the check at the next beat ends the session.
    const stream = await connect(paired.relay, hexToBytes(paired.daemon), key);
    vi.useFakeTimers();
    try {
      const end = vi.fn();
      stream.onEnd = end;
      stream.subscribe(0);
      vi.advanceTimersByTime(HEARTBEAT_MS + CHECK_MS - 1);
      expect(stream.ended).toBe(false);
      vi.advanceTimersByTime(1);
      expect(end).toHaveBeenCalledExactlyOnceWith(false);
      expect(vi.getTimerCount()).toBe(0);
    } finally {
      vi.useRealTimers();
      stream.close();
    }
  }, 30_000);
});
