// The service worker of the shell. It keeps no state that matters: a browser stops and starts it as
// it likes. Pages of the program get their bytes from the shell, which holds the connections; no
// request of the program ever goes on to the server that gives the shell.
//
// A page is opened in two steps. A navigation does not say which frame it is for, so the first
// answer is a gate: a tiny page that asks the shell around it. The shell gets the real page from
// the frame's computer, and the gate goes to the same address again with a ticket in its referrer.
import { TEXTS, errorPage, type Config, type Texts } from './texts.js';
import { gate } from './gate.js';

declare const __VERSION__: string;

// The part of the service worker types used here: the DOM types of the package do not have them.
interface WorkerClient {
  id: string;
  postMessage(message: unknown, transfer?: Transferable[]): void;
}
interface Worker {
  clients: {
    claim(): Promise<void>;
    get(id: string): Promise<WorkerClient | undefined>;
    matchAll(o: { type: 'window'; includeUncontrolled: boolean }): Promise<(WorkerClient & { frameType: string })[]>;
  };
  skipWaiting(): Promise<void>;
  addEventListener(type: string, listener: (event: never) => void): void;
}
interface ExtendableEvent {
  waitUntil(p: Promise<unknown>): void;
}
interface FetchEvent extends ExtendableEvent {
  request: Request;
  clientId: string;
  resultingClientId: string;
  respondWith(r: Response | Promise<Response>): void;
}

/** A request of the program's page as the browser made it. */
export interface PageRequest {
  method: string;
  headers: [string, string][];
  body: ArrayBuffer;
}

/** An answer, ready for the page. `null` stands for a network error. */
export interface PageResponse {
  status: number;
  headers: [string, string][];
  body: Uint8Array;
}

/** What the worker asks a shell. Each question comes with a port for the answer. */
export type Question =
  | { t: 'owns'; client: string }
  | { t: 'page'; ticket: string; path: string; client: string }
  | { t: 'fetch'; client: string; boot: string; path: string; redirect: RequestRedirect; request: PageRequest };

/** What a shell asks the worker. */
export type Order =
  | { t: 'claim' }
  | { t: 'whoami' }
  | { t: 'held'; token: string };

const worker = self as unknown as Worker;
const CACHE = `blindrelay-shell-${__VERSION__}`;
const INDEX = '/.blindrelay/';
const CONFIG = '/.blindrelay/shell/config.json';
/** The only paths that ever go to the server of the shell. */
const ASSETS = [INDEX, CONFIG, '/.blindrelay/shell/shell.js', '/.blindrelay/shell/style.css'];
/** A new one every time the worker starts. */
const BOOT = crypto.randomUUID();
const ANSWER_MS = 10_000;
const HOLD_MS = 60_000;

const held = new Map<string, Promise<PageRequest>>();
const owners = new Map<string, string>();

worker.addEventListener('install', (event: ExtendableEvent) => {
  const fill = async () => {
    const cache = await caches.open(CACHE);
    await cache.addAll(ASSETS.map((path) => new Request(path, { cache: 'reload' })));
    await worker.skipWaiting();
  };
  event.waitUntil(fill());
});

worker.addEventListener('activate', (event: ExtendableEvent) => {
  const clean = async () => {
    const names = (await caches.keys()).filter((n) => n.startsWith('blindrelay-shell-') && n !== CACHE);
    await Promise.all(names.map((n) => caches.delete(n)));
    await worker.clients.claim();
  };
  event.waitUntil(clean());
});

worker.addEventListener('message', (event: ExtendableEvent & MessageEvent<Order>) => {
  const answer = (value: unknown) => event.ports[0]?.postMessage(value);
  const order = event.data;
  if (order.t === 'claim') event.waitUntil(worker.clients.claim());
  if (order.t === 'whoami') answer((event.source as unknown as WorkerClient).id);
  if (order.t === 'held') {
    const request = held.get(order.token);
    held.delete(order.token);
    event.waitUntil(Promise.resolve(request).then((r) => answer(r ?? null), () => answer(null)));
  }
});

worker.addEventListener('fetch', (event: FetchEvent) => {
  const url = new URL(event.request.url);
  // Another origin is not the shell's server and not the program: the browser's own business.
  if (url.origin !== location.origin) return;
  // From here on nothing is left to the browser: it would ask the server of the shell.
  event.respondWith(answer(event, url).catch(() => failure('failed', 500)));
});

async function answer(event: FetchEvent, url: URL): Promise<Response> {
  const { request } = event;
  const navigation = request.mode === 'navigate';
  if (ASSETS.includes(url.pathname) && request.method === 'GET') return asset(url.pathname);
  if (url.pathname.startsWith('/.blindrelay')) return failure('failed', 404);
  if (navigation && request.destination === 'document') {
    // The shell takes the path from the address and opens it in a frame. It cannot take a form.
    return request.method === 'GET' ? asset(INDEX) : failure('notSent', 503);
  }
  if (navigation) return navigate(event, url);
  const owner = await ownerOf(event.clientId);
  if (!owner) return failure('noShell', 503);
  const question: Question = {
    t: 'fetch', client: event.clientId, boot: BOOT, path: url.pathname + url.search, redirect: request.redirect,
    request: await read(request),
  };
  return respond(await ask<PageResponse>(owner, question));
}

async function read(request: Request): Promise<PageRequest> {
  const body = await request.arrayBuffer();
  return { method: request.method, headers: [...request.headers], body };
}

async function navigate(event: FetchEvent, url: URL): Promise<Response> {
  const [, go, shell, ticket] = /^\/\.blindrelay\/(go)\/([^/]+)\/([^/]+)$/.exec(referrerPath(event.request)) ?? [];
  if (go && event.request.method === 'GET') {
    const client = await worker.clients.get(shell!);
    const question: Question = {
      t: 'page', ticket: ticket!, path: url.pathname + url.search, client: event.resultingClientId,
    };
    // A ticket works once. Without one (a reload, a step back) the page starts from its gate again.
    const page = client && (await ask<PageResponse | null>(client, question, ANSWER_MS).catch(() => null));
    if (page) {
      owners.set(event.resultingClientId, client.id);
      return respond(page);
    }
  }
  const token = crypto.randomUUID();
  const request = read(event.request);
  held.set(token, request);
  setTimeout(() => held.delete(token), HOLD_MS);
  event.waitUntil(request.catch(() => undefined));
  const html = `<!doctype html><html data-token="${token}" data-method="${encodeURIComponent(event.request.method)}">`
    + `<meta charset="utf-8"><script>(${gate.toString()})()</script>`;
  return new Response(html, {
    headers: {
      'content-type': 'text/html; charset=utf-8', 'cache-control': 'no-store', 'referrer-policy': 'same-origin',
      'content-security-policy': "frame-ancestors 'self'", 'x-frame-options': 'SAMEORIGIN',
    },
  });
}

function referrerPath(request: Request): string {
  const at = request.referrer ? new URL(request.referrer) : null;
  return at && at.origin === location.origin ? at.pathname : '';
}

/** The shell whose frame has this page. A worker that has just started asks them all. */
async function ownerOf(client: string): Promise<WorkerClient | null> {
  if (!client) return null;
  const known = owners.get(client);
  if (known) return (await worker.clients.get(known)) ?? null;
  const windows = await worker.clients.matchAll({ type: 'window', includeUncontrolled: true });
  const shells = windows.filter((w) => w.frameType === 'top-level' || w.frameType === 'auxiliary');
  const question: Question = { t: 'owns', client };
  const owns = shells.map(async (shell) => {
    if (!(await ask<boolean>(shell, question, ANSWER_MS))) throw new Error('not mine');
    owners.set(client, shell.id);
    return shell;
  });
  return Promise.any(owns).catch(() => null);
}

function ask<T>(shell: WorkerClient, question: Question, timeoutMs?: number): Promise<T> {
  return new Promise((resolve, reject) => {
    const { port1, port2 } = new MessageChannel();
    const timer = timeoutMs && setTimeout(() => reject(new Error('no answer')), timeoutMs);
    port1.onmessage = (e: MessageEvent<T>) => {
      clearTimeout(timer);
      // The shell may forget the answer now: it has not died with an older worker.
      port1.postMessage('got');
      resolve(e.data);
    };
    shell.postMessage(question, [port2]);
  });
}

function respond(r: PageResponse | null): Response {
  if (!r) return Response.error();
  const headers = new Headers();
  for (const [name, value] of r.headers) headers.append(name, value);
  const empty = [204, 205, 304].includes(r.status);
  return new Response(empty ? null : (r.body as Uint8Array<ArrayBuffer>), { status: r.status, headers });
}

async function asset(path: string): Promise<Response> {
  const cache = await caches.open(CACHE);
  const saved = (await cache.match(path)) ?? (await fetch(path));
  if (path !== INDEX) return saved;
  const headers = new Headers(saved.headers);
  headers.set('content-security-policy', "frame-ancestors 'none'");
  return new Response(saved.body, { status: saved.status, headers });
}

async function failure(text: keyof Texts, status: number): Promise<Response> {
  const config = await asset(CONFIG).then((r) => r.json() as Promise<Config>).catch(() => null);
  const html = errorPage({ ...TEXTS, ...config?.texts }, text, false);
  return new Response(html, { status, headers: { 'content-type': 'text/html; charset=utf-8' } });
}
