// The shell: the page around the program's pages. It pairs, holds one connection per computer and
// gives every frame the pages of its own computer. The service worker (service-worker.ts) sends it
// what the frames ask for.
import { hexToBytes, bytesToHex } from '@noble/hashes/utils.js';
import { sha256 } from '@noble/hashes/sha2.js';
import {
  BridgeError, browserHeaders, followRedirects, header, isRedirect, pageHeaders, type HttpRequest, type HttpResponse,
} from './bridge.js';
import { connect, pair } from './client.js';
import { daemonId, parseCode } from './code.js';
import type { KeyPair } from './crypto.js';
import { gate, type Shell } from './gate.js';
import { Link, type LinkState } from './link.js';
import type { Order, PageRequest, PageResponse, Question } from './service-worker.js';
import { Storage, type Computer } from './storage.js';
import { TEXTS, errorPage, explain, type Config, type Texts } from './texts.js';

const HOME = '/.blindrelay/';
const TAB = 'blindrelay.computer';
const enc = new TextEncoder();

const el = <T extends HTMLElement>(id: string) => document.getElementById(id) as T;

/** One computer in this tab. Its frame stays when another computer is selected. */
interface Open {
  computer: Computer;
  link: Link;
  frame: HTMLIFrameElement;
}

/** A request that must not be sent twice, until its page has the answer. */
interface Sent {
  boot: string;
  answer: Promise<PageResponse | null>;
}

class App implements Shell {
  private computers: Computer[] = [];
  private readonly open_ = new Map<string, Open>();
  private current: string | null = null;
  private adding = false;
  /** The pages ready for the worker, by ticket. */
  private readonly tickets = new Map<string, { path: string; computer: string; page: PageResponse }>();
  /** The computer of every page this tab has opened, by the browser's id of the page. */
  private readonly pages = new Map<string, string>();
  private readonly sent = new Map<string, Sent>();
  /** Tickets in a row that nobody took, by frame. */
  private readonly untaken = new WeakMap<Element, number>();

  constructor(
    private readonly storage: Storage,
    private readonly key: KeyPair,
    private readonly config: Config,
    private readonly texts: Texts,
    private readonly id: string,
    /** The page asked for in the address, for the first computer that opens. */
    private wanted: string,
  ) {}

  async start(): Promise<void> {
    navigator.serviceWorker.addEventListener('message', (e: MessageEvent<Question>) => this.question(e));
    navigator.serviceWorker.startMessages();
    window.addEventListener('online', () => this.retry());
    document.addEventListener('visibilitychange', () => {
      if (document.visibilityState === 'visible') this.retry();
    });
    el('add').onclick = () => {
      this.adding = true;
      this.draw();
    };
    el('cancel').onclick = () => {
      this.adding = false;
      el<HTMLTextAreaElement>('code').value = '';
      el('pair-error').hidden = true;
      this.draw();
    };
    el('remove').onclick = () => void this.remove();
    el('notice').querySelector('button')!.onclick = () => {
      el('notice').hidden = true;
    };
    el<HTMLInputElement>('device').value = this.texts.deviceName;
    el('pair').onsubmit = (e) => {
      e.preventDefault();
      void this.pair();
    };
    this.computers = await this.storage.computers();
    const id = await this.first();
    if (id) await this.select(id);
    else this.draw();
  }

  /** The computer of a new tab: its own from before a reload, that of the page it came from, or the last one. */
  private async first(): Promise<string | null> {
    const known = (id: string | null) => (this.computers.some((c) => c.id === id) ? id : null);
    const own = known(sessionStorage.getItem(TAB));
    if (own) return own;
    if (this.wanted === '/') return known(await this.storage.selected()) ?? this.computers[0]?.id ?? null;
    if (this.computers.length === 1) return this.computers[0]!.id;
    // A page of one computer must not open from another one, so when it is not clear the person says.
    const from = known(await askOtherTabs(document.referrer));
    if (!from && this.computers.length > 0) this.notice(this.texts.choose);
    return from;
  }

  // ---- What the person sees ----

  private draw(): void {
    const open = this.current ? this.open_.get(this.current) : undefined;
    const state = open && this.state(open);
    const nav = el('computers');
    nav.replaceChildren(...this.computers.map((c) => {
      const button = document.createElement('button');
      button.type = 'button';
      button.textContent = c.name;
      button.dataset.computer = c.id;
      button.title = c.id;
      button.setAttribute('aria-pressed', String(c.id === this.current && !this.adding));
      button.onclick = () => void this.select(c.id);
      return button;
    }));
    nav.hidden = el('add').hidden = this.computers.length === 0;
    const status = el('status');
    status.textContent = state ? this.texts[state] : '';
    status.dataset.state = state ?? '';
    // A refusal has no known reason, so the person may pair again while the shell goes on trying.
    const asks = this.adding || !open || state === 'revoked' || state === 'refused';
    const choosing = !this.adding && !open && this.computers.length > 0;
    el('panel').hidden = !asks || choosing;
    const reason = el('reason');
    reason.hidden = this.adding || !(state === 'revoked' || state === 'refused');
    reason.textContent = reason.hidden ? '' : this.texts[state!];
    el('submit').textContent = reason.hidden ? this.texts.pair : this.texts.pairAgain;
    el('cancel').hidden = !this.adding || this.computers.length === 0;
    el('remove').hidden = reason.hidden;
    for (const o of this.open_.values()) o.frame.hidden = asks || o !== open;
    document.title = (!asks && title(open.frame)) || this.texts.title;
  }

  private state(open: Open): LinkState {
    return open.computer.revoked ? 'revoked' : open.link.state;
  }

  private notice(text: string): void {
    const notice = el('notice');
    notice.firstElementChild!.textContent = text;
    notice.hidden = false;
  }

  private retry(): void {
    for (const { link } of this.open_.values()) link.retry();
  }

  // ---- Computers ----

  private async select(id: string): Promise<void> {
    const computer = this.computers.find((c) => c.id === id);
    if (!computer) return;
    this.adding = false;
    this.current = id;
    sessionStorage.setItem(TAB, id);
    if (!this.open_.has(id)) this.begin(computer);
    this.draw();
    await this.storage.select(id);
  }

  private begin(computer: Computer): void {
    const frame = document.createElement('iframe');
    frame.dataset.computer = computer.id;
    frame.title = computer.name;
    frame.addEventListener('load', () => this.draw());
    const link = new Link(async () => {
      if (computer.revoked) throw new Error('relay.revoked');
      const session = await connect(computer.relay, hexToBytes(computer.key), this.key);
      if (session.daemonName && session.daemonName !== computer.name) {
        computer.name = frame.title = session.daemonName;
        await this.storage.save(computer);
      }
      return session;
    });
    this.open_.set(computer.id, { computer, link, frame });
    link.onState = (state) => {
      if (state === 'revoked') {
        computer.revoked = true;
        void this.storage.save(computer);
      }
      this.draw();
    };
    // The browser said nothing about a computer that was revoked before: there is nothing to try.
    if (computer.revoked) {
      link.stop();
      return;
    }
    frame.src = this.wanted;
    this.wanted = '/';
    el('frames').append(frame);
  }

  /** Forgets a computer's connection and frame in this tab. */
  private end(id: string): void {
    const open = this.open_.get(id);
    if (!open) return;
    open.link.onState = null;
    open.link.stop();
    open.frame.remove();
    this.open_.delete(id);
    for (const [page, computer] of this.pages) if (computer === id) this.pages.delete(page);
  }

  private async remove(): Promise<void> {
    const id = this.current;
    if (!id || !window.confirm(this.texts.removeConfirm)) return;
    this.end(id);
    await this.storage.remove(id);
    this.computers = this.computers.filter((c) => c.id !== id);
    this.current = null;
    sessionStorage.removeItem(TAB);
    if (this.computers[0]) await this.select(this.computers[0].id);
    else this.draw();
  }

  /** The code goes from the field to `pair` and nowhere else: not to an address, a log or a store. */
  private async pair(): Promise<void> {
    const field = el<HTMLTextAreaElement>('code');
    const submit = el<HTMLButtonElement>('submit');
    const error = el('pair-error');
    const code = field.value;
    error.hidden = true;
    submit.disabled = true;
    submit.textContent = this.texts.pairing;
    try {
      parseCode(this.config.prefix, code);
      const name = el<HTMLInputElement>('device').value.trim() || this.texts.deviceName;
      const paired = await pair(code, this.key, { prefix: this.config.prefix, name, kind: 'browser' });
      field.value = '';
      const id = daemonId(hexToBytes(paired.daemon));
      const before = this.computers.find((c) => c.id === id);
      const computer: Computer = {
        id, key: paired.daemon, relay: paired.relay, name: before?.name ?? id.slice(0, 8), revoked: false,
      };
      await this.storage.save(computer);
      this.computers = [...this.computers.filter((c) => c.id !== id), computer];
      this.end(id);
      await this.select(id);
    } catch (e) {
      const why = e instanceof Error ? e.message : '';
      const text = why.startsWith('code.') ? 'badCode' : why === 'relay.unreachable' ? 'unreachable' : 'pairFailed';
      error.textContent = this.texts[text];
      error.hidden = false;
      this.draw();
    } finally {
      submit.disabled = false;
    }
  }

  // ---- Pages ----

  /** Called by the gate in a frame. */
  async open(frame: Element, path: string, hash: string, token: string | null, method: string): Promise<{ ticket: string; to: string }> {
    const computer = (frame as HTMLElement).dataset.computer!;
    const untaken = (this.untaken.get(frame) ?? 0) + 1;
    this.untaken.set(frame, untaken);
    // Never happens while the worker works. If it does, stop: each turn asks the program again.
    if (untaken > 5) throw new Error('the pages do not arrive');
    const read = method === 'GET';
    let page: PageResponse;
    let to = path + hash;
    try {
      const held = token ? await order<PageRequest | null>({ t: 'held', token }) : null;
      // The worker was stopped with the form in its memory: it went nowhere.
      if (!held && !read) throw new BridgeError('bridge.not_sent', 'not-sent');
      const got = await this.send(computer, path, held ?? { method: 'GET', headers: [['accept', 'text/html']], body: new ArrayBuffer(0) });
      if (got.path !== path) to = got.path.includes('#') ? got.path : got.path + hash;
      page = { ...got.response, headers: pageHeaders(got.response.headers) };
    } catch (e) {
      const { text, status, rule } = this.failed(e, read);
      page = {
        status, headers: [['content-type', 'text/html; charset=utf-8'], ['x-blindrelay-error', rule]],
        body: enc.encode(errorPage(this.texts, text, read && rule !== 'relay.revoked')),
      };
    }
    const ticket = bytesToHex(crypto.getRandomValues(new Uint8Array(16)));
    this.tickets.set(ticket, { path: to.replace(/#.*/s, ''), computer, page });
    return { ticket: `${HOME}go/${this.id}/${ticket}`, to };
  }

  private failed(e: unknown, read: boolean) {
    const why = explain(e, read);
    if (why.text === 'unknown') this.notice(this.texts.unknown);
    return why;
  }

  private async send(computer: string, path: string, request: PageRequest) {
    const open = this.open_.get(computer);
    if (!open) throw new BridgeError('bridge.no_shell', 'not-sent');
    const req: HttpRequest = {
      method: request.method, path, headers: browserHeaders(request.headers), body: new Uint8Array(request.body),
    };
    const got = await followRedirects((r) => open.link.request(r), req);
    checkEncoding(got.response);
    return got;
  }

  private question(event: MessageEvent<Question>): void {
    const port = event.ports[0];
    const q = event.data;
    if (!port) return;
    if (q.t === 'owns') return port.postMessage(this.pages.has(q.client));
    if (q.t === 'page') {
      const ready = this.tickets.get(q.ticket);
      this.tickets.delete(q.ticket);
      if (!ready || ready.path !== q.path) return port.postMessage(null);
      this.pages.set(q.client, ready.computer);
      const { frame } = this.open_.get(ready.computer) ?? {};
      if (frame) this.untaken.delete(frame);
      return port.postMessage(ready.page);
    }
    void this.fetch(q, port);
  }

  /**
   * A request of a page's own. A browser that stops the worker gives the same request to the next
   * one, so a request that is not a read is looked up first: the second one gets the first answer.
   */
  private async fetch(q: Question & { t: 'fetch' }, port: MessagePort): Promise<void> {
    const { method, headers, body } = q.request;
    if (method === 'GET' || method === 'HEAD') return port.postMessage(await this.answer(q));
    const key = JSON.stringify([q.client, method, q.path, headers, bytesToHex(sha256(new Uint8Array(body)))]);
    let sent = this.sent.get(key);
    if (!sent || sent.boot === q.boot) {
      sent = { boot: q.boot, answer: this.answer(q) };
      this.sent.set(key, sent);
    }
    const mine = sent;
    const forget = () => {
      if (this.sent.get(key) === mine) this.sent.delete(key);
    };
    port.onmessage = forget;
    port.postMessage(await mine.answer);
    // Nobody took it: a new worker asks at once or never.
    setTimeout(forget, 10_000);
  }

  private async answer(q: Question & { t: 'fetch' }): Promise<PageResponse | null> {
    const read = q.request.method === 'GET' || q.request.method === 'HEAD';
    try {
      const computer = this.pages.get(q.client)!;
      if (q.redirect === 'follow') return (await this.send(computer, q.path, q.request)).response;
      const open = this.open_.get(computer);
      if (!open) throw new BridgeError('bridge.no_shell', 'not-sent');
      const response = await open.link.request({
        method: q.request.method, path: q.path, headers: browserHeaders(q.request.headers), body: new Uint8Array(q.request.body),
      });
      checkEncoding(response);
      // The page sees only that there was a redirect, and the browser follows nothing.
      return isRedirect(response) && q.redirect === 'error' ? null : response;
    } catch (e) {
      const { text, status, rule } = this.failed(e, read);
      return {
        status, headers: [['content-type', 'text/plain; charset=utf-8'], ['x-blindrelay-error', rule]],
        body: enc.encode(this.texts[text]),
      };
    }
  }

  /** The computer of the only frames in this tab that show this address. */
  showing(address: string): string[] {
    return [...this.open_.values()].filter((o) => href(o.frame) === address).map((o) => o.computer.id);
  }
}

/** The browser does not undo an encoding of an answer that comes from a service worker. */
function checkEncoding(r: HttpResponse): void {
  const encoding = header(r.headers, 'content-encoding');
  if (encoding && encoding !== 'identity') throw new BridgeError('bridge.encoding', 'answered');
}

function title(frame: HTMLIFrameElement): string {
  try {
    return frame.contentDocument?.title ?? '';
  } catch {
    return ''; // The frame has gone to another origin.
  }
}

function href(frame: HTMLIFrameElement): string | null {
  try {
    return frame.contentWindow?.location.href.replace(/#.*/s, '') ?? null;
  } catch {
    return null;
  }
}

/** Asks the worker. It answers from its memory, so no answer means that it has started anew. */
function order<T>(what: Order): Promise<T> {
  return new Promise((resolve, reject) => {
    const { port1, port2 } = new MessageChannel();
    const timer = setTimeout(() => reject(new BridgeError('bridge.not_sent', 'not-sent')), 10_000);
    port1.onmessage = (e: MessageEvent<T>) => {
      clearTimeout(timer);
      resolve(e.data);
    };
    navigator.serviceWorker.controller!.postMessage(what, [port2]);
  });
}

const tabs = new BroadcastChannel('blindrelay');

/** The computer whose page has this address in another tab, when there is only one. */
async function askOtherTabs(address: string): Promise<string | null> {
  if (!address) return null;
  const found = new Set<string>();
  const listen = (e: MessageEvent<{ showing?: string[] }>) => e.data.showing?.forEach((id) => found.add(id));
  tabs.addEventListener('message', listen);
  tabs.postMessage({ where: address });
  await new Promise((go) => setTimeout(go, 300));
  tabs.removeEventListener('message', listen);
  return found.size === 1 ? [...found][0]! : null;
}

/** Waits until the service worker has this page: no frame may open before that. */
async function controlled(): Promise<void> {
  if (!('serviceWorker' in navigator)) throw new Error('no service worker');
  const { serviceWorker } = navigator;
  await serviceWorker.register('/.blindrelay-sw.js', { scope: '/', updateViaCache: 'none' });
  const { active } = await serviceWorker.ready;
  if (serviceWorker.controller) return;
  await new Promise<void>((resolve, reject) => {
    serviceWorker.addEventListener('controllerchange', () => resolve(), { once: true });
    setTimeout(() => reject(new Error('no service worker')), 10_000);
    active!.postMessage({ t: 'claim' } satisfies Order);
  });
}

async function main(): Promise<void> {
  const { pathname, search, hash } = location;
  const wanted = pathname.startsWith('/.blindrelay') ? '/' : pathname + search + hash;
  // At once: a reload with this address could ask the server of the shell for a page of the program.
  history.replaceState(null, '', HOME);
  const config = (await (await fetch(`${HOME}shell/config.json`)).json()) as Config;
  const texts: Texts = { ...TEXTS, ...config.texts };
  document.title = texts.title;
  for (const node of document.querySelectorAll<HTMLElement>('[data-text]')) {
    node.textContent = texts[node.dataset.text as keyof Texts];
  }
  try {
    await controlled();
  } catch {
    el('status').textContent = texts.unsupported;
    return;
  }
  const storage = await Storage.open();
  const app = new App(storage, await storage.deviceKey(), config, texts, await order<string>({ t: 'whoami' }), wanted);
  (window as unknown as { blindrelay: Shell }).blindrelay = app;
  tabs.addEventListener('message', (e: MessageEvent<{ where?: string }>) => {
    if (!e.data.where) return;
    const showing = app.showing(e.data.where);
    if (showing.length > 0) tabs.postMessage({ showing });
  });
  await app.start();
}

let inside = false;
try {
  inside = window.parent !== window && 'blindrelay' in window.parent;
} catch {
  // The page around this one is of another origin.
}
// The server of the shell gives this page for any address. In a frame it is only one more gate.
if (inside) gate();
else void main();
