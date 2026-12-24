// HTTP requests inside the calls of a session (crates/blindrelay/src/bridge.rs): what goes over the
// wire, and the rules a browser keeps for the answers.
import type { DeviceSession } from './client.js';

/** The path of a call that carries one HTTP request (`HTTP_PATH` in Rust). */
export const HTTP_PATH = '/.blindrelay/http';

export interface HttpRequest {
  method: string;
  /** A path of the program with its query. */
  path: string;
  /** Names and values in order; a name may repeat. */
  headers: [string, string][];
  body: Uint8Array;
}

export interface HttpResponse {
  status: number;
  headers: [string, string][];
  body: Uint8Array;
}

/**
 * What became of a request that failed:
 * - `not-sent`: nothing went out;
 * - `unknown`: it went out and no answer came, so the program may have handled it;
 * - `answered`: the answer itself is the failure.
 */
export type Outcome = 'not-sent' | 'unknown' | 'answered';

export class BridgeError extends Error {
  constructor(
    /** A fixed word such as `relay.closed` or `bridge.target`. */
    readonly rule: string,
    readonly outcome: Outcome,
  ) {
    super(rule);
    this.name = 'BridgeError';
  }
}

/** Sends one HTTP request to the daemon of a session. It never follows a redirect. */
export async function httpRequest(
  session: Pick<DeviceSession, 'request'>, req: HttpRequest, timeoutMs = 120_000,
): Promise<HttpResponse> {
  const body = { method: req.method, path: req.path, headers: req.headers, body: toBase64(req.body) };
  let got;
  try {
    got = await session.request('POST', HTTP_PATH, body, timeoutMs);
  } catch (e) {
    const rule = e instanceof Error ? e.message : 'relay.failed';
    throw new BridgeError(rule, rule === 'relay.timeout' ? 'unknown' : 'not-sent');
  }
  // The session ended with the call in flight.
  if (got.status === 0) throw new BridgeError('relay.closed', 'unknown');
  if (got.status === 200) return readResponse(got.body);
  const rule = (got.body as { rule?: unknown } | null)?.rule;
  const known = typeof rule === 'string' && /^(bridge|relay)\.[a-z_]+$/.test(rule);
  // A program with no bridge answers in its own words.
  throw new BridgeError(known ? rule : 'bridge.unsupported', 'answered');
}

function readResponse(given: unknown): HttpResponse {
  const r = given as { status: number; headers: [string, string][]; body: string } | null;
  const good = typeof r === 'object' && r !== null
    && Number.isInteger(r.status) && r.status >= 200 && r.status < 600
    && Array.isArray(r.headers)
    && r.headers.every((h) => Array.isArray(h) && h.length === 2 && h.every((x) => typeof x === 'string'))
    && typeof r.body === 'string';
  if (!good) throw new BridgeError('bridge.unsupported', 'answered');
  try {
    return { status: r.status, headers: r.headers, body: fromBase64(r.body) };
  } catch {
    throw new BridgeError('bridge.unsupported', 'answered');
  }
}

/** All values of a header, joined as a browser joins them, or null. */
export function header(headers: [string, string][], name: string): string | null {
  const values = headers.filter(([n]) => n.toLowerCase() === name).map(([, v]) => v);
  return values.length > 0 ? values.join(', ') : null;
}

const BASE = 'http://program.invalid';

/**
 * Where a `Location` leads inside the program: a path, its query and its fragment. Null when it
 * leaves the program: any other address or host, even one that looks like the program's own.
 */
export function localRedirect(from: string, location: string): string | null {
  let to: URL;
  try {
    to = new URL(location, BASE + from);
  } catch {
    return null;
  }
  const local = to.origin === BASE && !to.username && !to.password && !/^[a-z][a-z0-9+.-]*:/i.test(location.trim());
  return local && !to.pathname.startsWith('//') ? to.pathname + to.search + to.hash : null;
}

const REDIRECTS = [301, 302, 303, 307, 308];

/** True for a redirect that names a place. */
export function isRedirect(r: HttpResponse): boolean {
  return REDIRECTS.includes(r.status) && header(r.headers, 'location') !== null;
}

/**
 * Sends a request and follows its redirects inside the program, at most 20 of them. `path` is
 * where the answer came from, with a fragment when a redirect had one.
 */
export async function followRedirects(
  send: (req: HttpRequest) => Promise<HttpResponse>, req: HttpRequest,
): Promise<{ response: HttpResponse; path: string }> {
  let hash = '';
  for (let hops = 0; ; hops++) {
    const response = await send(req);
    if (!isRedirect(response)) return { response, path: req.path + hash };
    if (hops === 20) throw new BridgeError('bridge.redirects', 'answered');
    const next = localRedirect(req.path, header(response.headers, 'location')!);
    if (next === null) throw new BridgeError('bridge.redirect', 'answered');
    const at = next.indexOf('#');
    const path = at < 0 ? next : next.slice(0, at);
    hash = at < 0 ? hash : next.slice(at);
    const read = (response.status === 303 && req.method !== 'HEAD')
      || (response.status < 303 && req.method === 'POST');
    req = read
      ? { method: 'GET', path, headers: req.headers.filter(([n]) => !/^content-/i.test(n)), body: new Uint8Array(0) }
      : { ...req, path };
  }
}

// These name the shell's own origin or this browser's page, not the program's.
const OWN = /^(origin|referer|upgrade-insecure-requests|sec-.*)$/i;

/** The headers of a browser's request that make sense to the program. */
export function browserHeaders(headers: Iterable<[string, string]>): [string, string][] {
  return [...headers].filter(([name]) => !OWN.test(name));
}

// What a service worker cannot see would go to the server of the shell: a page's own workers, its
// WebSockets and its frames (a sandboxed frame has no service worker). So a page has none of them.
const GUARD = "worker-src 'none'; frame-src 'none'; object-src 'none'; "
  + "connect-src http: https: data: blob:; frame-ancestors 'self'";
const DROPPED = [
  'clear-site-data', 'content-security-policy', 'content-security-policy-report-only', 'nel',
  'report-to', 'reporting-endpoints', 'x-frame-options',
];

/**
 * The headers of a page for the shell's frame. The page's own policy stays, without what keeps it
 * out of the frame and without reports, which would go past the service worker.
 */
export function pageHeaders(headers: [string, string][]): [string, string][] {
  const kept = headers.filter(([name]) => !DROPPED.includes(name.toLowerCase()));
  for (const policy of (header(headers, 'content-security-policy') ?? '').split(',')) {
    const directives = policy.split(';').map((d) => d.trim()).filter(Boolean);
    const sandbox = directives.find((d) => /^sandbox(\s|$)/i.test(d));
    // Such a page has an origin of its own, and its requests would pass the service worker by.
    if (sandbox && !/\ballow-same-origin\b/i.test(sandbox)) throw new BridgeError('bridge.sandbox', 'answered');
    const own = directives.filter((d) => !/^(frame-ancestors|report-uri|report-to)(\s|$)/i.test(d));
    if (own.length > 0) kept.push(['content-security-policy', own.join('; ')]);
  }
  kept.push(['content-security-policy', GUARD], ['x-frame-options', 'SAMEORIGIN']);
  return kept;
}

export function toBase64(bytes: Uint8Array): string {
  const parts: string[] = [];
  // A multiple of three, so the parts join with no padding between them.
  for (let at = 0; at < bytes.length; at += 24_576) {
    parts.push(btoa(String.fromCharCode(...bytes.subarray(at, at + 24_576))));
  }
  return parts.join('');
}

export function fromBase64(text: string): Uint8Array {
  const bin = atob(text);
  const out = new Uint8Array(bin.length);
  for (let i = 0; i < bin.length; i++) out[i] = bin.charCodeAt(i);
  return out;
}
