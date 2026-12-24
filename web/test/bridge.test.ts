// The rules of the HTTP bridge that need no browser and no Rust.
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import {
  BridgeError, browserHeaders, followRedirects, fromBase64, header, httpRequest, localRedirect, pageHeaders, toBase64,
  type HttpRequest, type HttpResponse,
} from '../src/bridge.js';
import { Link, WAIT_MS, type LinkSession, type LinkState } from '../src/link.js';
import { MAX_MESSAGE, Session } from '../src/session.js';
import { TEXTS, errorPage, explain } from '../src/texts.js';

const bytes = (text: string) => new TextEncoder().encode(text);
const get = (path = '/'): HttpRequest => ({ method: 'GET', path, headers: [], body: bytes('') });
const post = (path = '/', body = 'a=b'): HttpRequest =>
  ({ method: 'POST', path, headers: [['content-type', 'text/plain'], ['x-a', '1']], body: bytes(body) });
const ok = (over: Partial<HttpResponse> = {}): HttpResponse => ({ status: 200, headers: [], body: bytes('ok'), ...over });
const wire = (r: HttpResponse) => ({ status: 200, body: { ...r, body: toBase64(r.body) } });

describe('the wire', () => {
  it('keeps every byte', () => {
    const all = Uint8Array.from({ length: 100_001 }, (_, i) => i * 7);
    expect(fromBase64(toBase64(all))).toEqual(all);
    expect(toBase64(all)).toBe(Buffer.from(all).toString('base64'));
  });

  it('says what became of a failed request', async () => {
    const outcome = (request: () => Promise<unknown>) =>
      httpRequest({ request } as never, post()).catch((e: BridgeError) => [e.rule, e.outcome]);
    expect(await outcome(() => Promise.reject(new Error('relay.closed')))).toEqual(['relay.closed', 'not-sent']);
    expect(await outcome(() => Promise.reject(new Error('relay.too_large')))).toEqual(['relay.too_large', 'not-sent']);
    expect(await outcome(() => Promise.reject(new Error('relay.timeout')))).toEqual(['relay.timeout', 'unknown']);
    expect(await outcome(async () => ({ status: 0, body: {} }))).toEqual(['relay.closed', 'unknown']);
    expect(await outcome(async () => ({ status: 400, body: { rule: 'bridge.header' } }))).toEqual(['bridge.header', 'answered']);
    // A program with no bridge: its own 404, or an answer that is not of the bridge.
    for (const old of [{ status: 404, body: null }, { status: 200, body: { path: '/' } }, { status: 200, body: null }]) {
      expect(await outcome(async () => old)).toEqual(['bridge.unsupported', 'answered']);
    }
  });

  it('refuses a message over 16 MiB before it encrypts anything', () => {
    const encryptWithAd = vi.fn((_: Uint8Array, plain: Uint8Array) => plain);
    const session = new Session({ send: { encryptWithAd } } as never);
    expect(() => session.seal('x'.repeat(MAX_MESSAGE - 1))).toThrow('relay.too_large');
    expect(encryptWithAd).not.toHaveBeenCalled();
    expect(session.seal('x'.repeat(MAX_MESSAGE - 2))).toHaveLength(257);
  });
});

describe('redirects', () => {
  it('stay inside the program', () => {
    const from = '/a/b?x=1';
    expect(localRedirect(from, '/c?d=1#e')).toBe('/c?d=1#e');
    expect(localRedirect(from, 'c')).toBe('/a/c');
    expect(localRedirect(from, '../c')).toBe('/c');
    expect(localRedirect(from, '?y=2')).toBe('/a/b?y=2');
    for (const out of [
      'http://other.example/', '//other.example/', '/\\other.example', '\\\\other.example', '/\t/other.example',
      ' https://other.example', 'javascript:alert(1)', 'data:,x', 'http://program.invalid/', '/.//other.example', 'http://[',
    ]) expect(localRedirect(from, out), out).toBeNull();
  });

  it('are followed as a browser does', async () => {
    const seen: HttpRequest[] = [];
    const through = (status: number, location = '/next?a=1#part') => followRedirects(async (req) => {
      seen.push(req);
      return seen.length === 1 ? ok({ status, headers: [['Location', location]] }) : ok();
    }, post('/save'));
    expect((await through(303)).path).toBe('/next?a=1#part');
    expect(seen[1]).toEqual({ method: 'GET', path: '/next?a=1', headers: [['x-a', '1']], body: bytes('') });
    seen.length = 0;
    await through(307);
    expect(seen[1]).toEqual({ ...post('/save'), path: '/next?a=1' });
    seen.length = 0;
    await expect(through(302, 'https://other.example/')).rejects.toMatchObject({ rule: 'bridge.redirect' });
    expect(seen).toHaveLength(1);
    const loop = followRedirects(async () => ok({ status: 302, headers: [['location', '/']] }), get());
    await expect(loop).rejects.toMatchObject({ rule: 'bridge.redirects' });
  });
});

describe('headers', () => {
  it('of a request do not name the shell', () => {
    const given: [string, string][] = [['accept', '*/*'], ['origin', 'https://a'], ['Referer', 'https://a/'], ['sec-ch-ua', 'x']];
    expect(browserHeaders(given)).toEqual([['accept', '*/*']]);
  });

  it('of a page keep its policy and close the ways past the worker', () => {
    const headers = pageHeaders([
      ['Content-Security-Policy', "default-src 'self'; frame-ancestors 'none'; report-uri /r"],
      ['content-security-policy', 'frame-ancestors x'], ['X-Frame-Options', 'DENY'], ['Clear-Site-Data', '"*"'], ['x-a', '1'],
    ]);
    const policy = header(headers, 'content-security-policy')!;
    expect(policy).toMatch(/^default-src 'self', worker-src 'none'; frame-src 'none'/);
    expect(policy).not.toMatch(/report-uri|frame-ancestors x/);
    expect(headers.filter(([n]) => n.toLowerCase() !== 'content-security-policy')).toEqual([['x-a', '1'], ['x-frame-options', 'SAMEORIGIN']]);
    expect(() => pageHeaders([['content-security-policy', 'sandbox allow-scripts']])).toThrow('bridge.sandbox');
    pageHeaders([['content-security-policy', 'sandbox allow-same-origin']]);
  });
});

/** A session whose calls the test answers, breaks or leaves hanging. */
class Fake implements LinkSession {
  ended = false;
  revoked = false;
  onEnd: ((revoked: boolean) => void) | null = null;
  calls: { path: string; answer: (r: { status: number; body: unknown }) => void }[] = [];
  keepAlive = vi.fn();
  request = ((_m: string, _p: string, body: { path: string }) => {
    if (this.ended) return Promise.reject(new Error('relay.closed'));
    return new Promise((answer) => this.calls.push({ path: body.path, answer: answer as never }));
  }) as LinkSession['request'];
  close = () => this.end(false);
  end(revoked: boolean): void {
    if (this.ended) return;
    this.ended = true;
    this.revoked = revoked;
    for (const c of this.calls) c.answer({ status: 0, body: null });
    this.onEnd?.(revoked);
  }
}

describe('a link', () => {
  beforeEach(() => void vi.useFakeTimers());
  afterEach(() => void vi.useRealTimers());

  function link(opens: (() => Promise<Fake>)[] = []) {
    const sessions: Fake[] = [];
    const states: LinkState[] = [];
    const open = vi.fn(async () => {
      const next = opens.shift();
      const s = next ? await next() : new Fake();
      sessions.push(s);
      return s;
    });
    const l = new Link(open);
    l.onState = (s) => states.push(s);
    return { l, sessions, states, open };
  }
  const later = (ms = 1_000) => vi.advanceTimersByTimeAsync(ms);

  it('sends a read again after a break', async () => {
    const { l, sessions, states } = link();
    const answer = l.request(get('/a'));
    await later(0);
    sessions[0]!.end(false);
    await later();
    expect(states).toEqual(['connected', 'lost', 'connected']);
    sessions[1]!.calls[0]!.answer(wire(ok()));
    expect((await answer).body).toEqual(bytes('ok'));
    l.stop();
  });

  it('never sends a form twice', async () => {
    const { l, sessions } = link();
    const answer = l.request(post('/save')).catch((e: BridgeError) => [e.rule, e.outcome]);
    await later(0);
    expect(sessions[0]!.calls).toHaveLength(1);
    sessions[0]!.end(false);
    expect(await answer).toEqual(['relay.closed', 'unknown']);
    await later(60_000);
    expect(sessions.slice(1).flatMap((s) => s.calls)).toEqual([]);
    l.stop();
  });

  it('sends a form that has not gone out when the connection is back', async () => {
    const { l, sessions } = link([() => Promise.reject(new Error('relay.unreachable'))]);
    const answer = l.request(post('/save'));
    await later();
    expect(sessions[0]!.calls).toHaveLength(1);
    sessions[0]!.calls[0]!.answer(wire(ok()));
    expect((await answer).status).toBe(200);
    l.stop();
  });

  it('stops only when the computer said that the device is revoked', async () => {
    const closed = () => Promise.reject(new Error('relay.closed'));
    const { l, sessions, states, open } = link([closed, closed]);
    await later(5_000);
    expect(states).toEqual(['refused', 'refused', 'connected']);
    sessions[0]!.end(true);
    await later(120_000);
    expect(states.at(-1)).toBe('revoked');
    expect(open).toHaveBeenCalledTimes(3);
    await expect(l.request(get())).rejects.toMatchObject({ rule: 'relay.revoked', outcome: 'not-sent' });
  });

  it('does not wait for a connection for ever', async () => {
    const { l } = link(Array.from({ length: 50 }, () => () => Promise.reject(new Error('relay.unreachable'))));
    const answer = l.request(get()).catch((e: BridgeError) => [e.rule, e.outcome]);
    await later(WAIT_MS);
    expect(await answer).toEqual(['relay.offline', 'not-sent']);
    l.stop();
  });
});

describe('the words', () => {
  it('say that a form may have succeeded, and only then', () => {
    expect(explain(new BridgeError('relay.closed', 'unknown'), false).text).toBe('unknown');
    expect(explain(new BridgeError('relay.timeout', 'unknown'), false).text).toBe('unknown');
    expect(explain(new BridgeError('relay.closed', 'unknown'), true).text).toBe('offline');
    expect(explain(new BridgeError('relay.offline', 'not-sent'), false).text).toBe('offline');
    expect(explain(new Error('x'), false).text).toBe('failed');
  });

  it('are text in the page, not markup', () => {
    const page = errorPage({ ...TEXTS, offline: '<b>"&' }, 'offline', true);
    expect(page).toContain('&lt;b>&quot;&amp;');
    expect(page).toContain(TEXTS.tryAgain);
    expect(errorPage(TEXTS, 'unknown', false)).not.toContain(TEXTS.tryAgain);
  });
});
