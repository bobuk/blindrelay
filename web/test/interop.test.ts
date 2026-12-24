// The browser package against the real Rust relay and daemon: `cargo build -p blindrelay --example echo
// --features server` first, then BLINDRELAY_ECHO=target/debug/examples/echo npm test. The same value
// works when CARGO_TARGET_DIR is set: `target/` then means that folder. Without BLINDRELAY_ECHO the
// test is skipped; with it, a binary that cannot start is a failure.
import { resolve } from 'node:path';
import { afterAll, beforeAll, describe, expect, it, vi } from 'vitest';
import { hexToBytes } from '@noble/hashes/utils.js';
import { CHECK_MS, HEARTBEAT_MS, connect, pair, type DeviceSession } from '../src/client.js';
import { BridgeError, followRedirects, header, httpRequest, type HttpRequest } from '../src/bridge.js';
import { generateKeyPair } from '../src/crypto.js';
import type { ApiEvent } from '../src/messages.js';
import { MAX_MESSAGE } from '../src/session.js';
import { echoPath, startEcho, type Echo } from './echo-path.js';

const echo = process.env.BLINDRELAY_ECHO;
// The example of the HTTP bridge; `npm run test:bridge` builds it and sets this.
const bridge = process.env.BLINDRELAY_BRIDGE;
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

describe.skipIf(!bridge)('HTTP with the Rust bridge', () => {
  const lines: Record<string, unknown>[] = [];
  let child: Echo | undefined;
  let session: DeviceSession;
  afterAll(() => child?.stdin.end());

  beforeAll(async () => {
    const started = await startEcho(echoPath(bridge!, root), { line: (l) => lines.push(JSON.parse(l)) });
    child = started.child;
    const { code } = JSON.parse(started.first) as { code: string };
    const key = generateKeyPair();
    const paired = await pair(code, key, { prefix: 'bridge1', name: 'vitest' });
    session = await connect(paired.relay, hexToBytes(paired.daemon), key);
  }, 30_000);

  const text = (bytes: Uint8Array) => new TextDecoder().decode(bytes);
  const get = (path: string, headers: [string, string][] = []): HttpRequest => ({ method: 'GET', path, headers, body: new Uint8Array(0) });
  const save = (size: number): HttpRequest => ({ method: 'POST', path: '/save', headers: [], body: new Uint8Array(size).fill(97) });
  const saved = () => lines.filter((l) => 'saved' in l).length;
  const failure = (req: HttpRequest) => httpRequest(session, req).then(() => null, (e: BridgeError) => [e.rule, e.outcome]);

  it('carries pages, bytes, forms and redirects', async () => {
    const page = await httpRequest(session, get('/about?a=1&b=%20'));
    expect(page.status).toBe(200);
    expect(header(page.headers, 'content-type')).toBe('text/html; charset=utf-8');
    expect(text(page.body)).toContain('a=1&amp;b=%20');
    const logo = await httpRequest(session, get('/logo.png'));
    expect([...logo.body.slice(0, 8)]).toEqual([0x89, 0x50, 0x4e, 0x47, 13, 10, 26, 10]);
    const form = await httpRequest(session, { ...save(0), headers: [['content-type', 'text/plain'], ['x-a', '1'], ['x-a', '2']], body: new TextEncoder().encode('я=1') });
    expect(text(form.body)).toContain('<pre id=form>я=1</pre>');
    expect((await httpRequest(session, get('/none'))).status).toBe(404);
    // It comes back as it is, and only the browser's side follows it.
    const moved = await httpRequest(session, get('/old'));
    expect([moved.status, header(moved.headers, 'location')]).toEqual([303, '/about?from=old']);
    const send = (r: HttpRequest) => httpRequest(session, r);
    expect((await followRedirects(send, get('/old'))).path).toBe('/about?from=old');
    await expect(followRedirects(send, get('/outside'))).rejects.toMatchObject({ rule: 'bridge.redirect' });
  });

  it('refuses other targets and spoofed headers', async () => {
    for (const path of ['http://127.0.0.1/', '//127.0.0.1/', '/\\127.0.0.1/', 'a', '/.blindrelay/ping']) {
      expect(await failure(get(path)), path).toEqual(['bridge.target', 'answered']);
    }
    for (const name of ['Host', 'X-Forwarded-For', 'X-Device-Id', 'Cookie', 'Connection']) {
      expect(await failure(get('/', [[name, 'x']])), name).toEqual(['bridge.header', 'answered']);
    }
    expect(await failure({ ...get('/'), method: 'CONNECT' })).toEqual(['bridge.http_method', 'answered']);
  });

  it('takes a message of 16 MiB both ways and says no to a longer one', async () => {
    // The size of a call with a body of this many base64 letters. Its id has one or two digits here.
    const call = (letters: number, id: number) => JSON.stringify({
      t: 'request', id, method: 'POST', path: '/.blindrelay/http', body: { method: 'POST', path: '/save', headers: [], body: '' },
    }).length + letters;
    const id = (session as unknown as { nextId: number }).nextId;
    const room = MAX_MESSAGE - call(0, id);
    const fits = Math.floor(room / 4) * 3;
    const before = saved();
    // One more group of base64 does not fit: it is not sent.
    expect(await failure(save(fits + 1))).toEqual(['relay.too_large', 'not-sent']);
    expect(saved()).toBe(before);
    // The biggest request arrives. The page with it is longer, so its answer is the error.
    expect(await failure(save(fits))).toEqual(['relay.too_large', 'answered']);
    expect(saved()).toBe(before + 1);

    // The same for the answer: how much a page adds to the text of its form is known from a small one.
    const small = await httpRequest(session, save(10));
    const extra = small.body.length - 10;
    const answer = JSON.stringify({
      t: 'response', id: 99, status: 200, body: { status: small.status, headers: small.headers, body: '' },
    }).length;
    const biggest = Math.floor((MAX_MESSAGE - answer) / 4) * 3;
    expect((await httpRequest(session, save(biggest - extra))).body.length).toBe(biggest);
    expect(await failure(save(biggest - extra + 1))).toEqual(['relay.too_large', 'answered']);
    expect(session.ended).toBe(false);
  }, 60_000);

  it('ends a session that sends too much, and says why', async () => {
    // Past the check of this package, as a wrong peer would do it.
    const inner = session as unknown as {
      session: { t: { send: { encryptWithAd(ad: Uint8Array, plain: Uint8Array): Uint8Array } } };
      sock: { send(wire: Uint8Array): void };
    };
    const chunk = new Uint8Array(65_519).fill(97);
    chunk[0] = 1;
    const ended = new Promise<boolean>((ok) => {
      session.onEnd = ok;
    });
    for (let i = 0; i < 257; i++) inner.sock.send(inner.session.t.send.encryptWithAd(new Uint8Array(0), chunk));
    expect(await ended).toBe(false);
    expect(session.refused).toBe('the message is larger than 16 MiB');
  }, 30_000);
});
