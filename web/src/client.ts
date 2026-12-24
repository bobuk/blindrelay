// The device side of the relay (crates/blindrelay/src/device.rs): pair with a
// code, open a session, call the daemon API and follow its event stream.
import { bytesToHex } from '@noble/hashes/utils.js';
import { concat, randomBytes, type KeyPair } from './crypto.js';
import { Initiator } from './handshake.js';
import { Session } from './session.js';
import { daemonId, parseCode } from './code.js';
import {
  API_VERSION, KIND_PAIR, KIND_SESSION,
  type ApiEvent, type ApiResponse, type DaemonMsg, type DeviceMsg, type Hello1,
} from './messages.js';
import { Socket } from './socket.js';

const enc = new TextEncoder();
const dec = new TextDecoder();

/** What a pairing leaves the device to keep. */
export interface Paired {
  daemon: string; // hex of the daemon key
  relay: string;
  deviceId: string;
}

function hello(): Hello1 {
  return { ts: Math.floor(Date.now() / 1000), nonce: bytesToHex(randomBytes(16)) };
}

/** Who pairs: the product's prefix, and what the daemon shows in its list of devices. */
export interface Me {
  prefix: string;
  name: string;
  kind?: string;
}

/** Pairs this device with the daemon of a code; a code works once. */
export async function pair(code: string, device: KeyPair, me: Me): Promise<Paired> {
  const c = parseCode(me.prefix, code);
  const h = { ...hello(), offer: bytesToHex(c.offer), name: me.name, kind: me.kind ?? 'phone' };
  const s = await DeviceSession.open(c.relay, c.daemon, device, c.secret, h);
  s.close();
  return { daemon: bytesToHex(c.daemon), relay: c.relay, deviceId: s.deviceId };
}

/** Opens a session with a daemon this device is paired with. */
export function connect(relay: string, daemon: Uint8Array, device: KeyPair): Promise<DeviceSession> {
  return DeviceSession.open(relay, daemon, device, null, hello());
}

/** How often a subscribed session checks its path, and how long the check may wait. */
export const HEARTBEAT_MS = 15_000;
export const CHECK_MS = 10_000;
/** A check waits on while at least this much of a long message goes out. */
const PROGRESS = 32_768;
/** The library on the daemon's side answers it (`PING_PATH` in Rust); any reply is good. */
const PING_PATH = '/.blindrelay/ping';

export class DeviceSession {
  private nextId = 1;
  private heartbeat?: ReturnType<typeof setInterval>;
  private checking = false;
  private lastWire = 0;

  // Browsers do not expose WebSocket Ping. Any daemon reply proves the path works; a check
  // with no reply ends the session, so the page can reconnect and resume. The reply comes after
  // what the daemon sends already, so each frame of a large picture gives the check more time.
  private check = (): void => {
    if (this.ended || this.checking) return;
    this.checking = true;
    this.call('GET', PING_PATH, undefined, CHECK_MS, true)
      .catch(() => undefined)
      .finally(() => {
        this.checking = false;
      });
  };

  private visibility = (): void => {
    if (globalThis.document?.visibilityState === 'visible') this.check();
  };

  private pending = new Map<number, (r: ApiResponse) => void>();
  onEvent: ((e: ApiEvent) => void) | null = null;
  onEnd: ((revoked: boolean) => void) | null = null;
  ended = false;
  revoked = false;
  /** Why the daemon ended the session, when it said so. A refusal is not a revocation. */
  refused: string | null = null;

  private constructor(
    private readonly sock: Socket,
    private readonly session: Session,
    readonly deviceId: string,
    readonly api: number,
    readonly daemonName: string,
  ) {
    sock.drain((wire) => this.receive(wire));
    sock.onClose = () => this.end(false);
  }

  static async open(
    relay: string, daemon: Uint8Array, device: KeyPair, psk: Uint8Array | null, h: Hello1,
  ): Promise<DeviceSession> {
    const sock = await Socket.open(`${relay}/v1/device/${daemonId(daemon)}`);
    try {
      const hs = new Initiator(device, daemon, psk);
      const m1 = hs.writeMessage1(enc.encode(JSON.stringify(h)));
      sock.send(concat(Uint8Array.of(psk ? KIND_PAIR : KIND_SESSION), m1));
      const { payload, transport } = hs.readMessage2(await sock.next());
      const { api } = JSON.parse(dec.decode(payload)) as { api: number };
      const session = new Session(transport);
      for (const w of session.seal({ t: 'hello', api: API_VERSION } satisfies DeviceMsg)) sock.send(w);
      for (;;) {
        const msg = session.open<DaemonMsg>(await sock.next());
        if (!msg) continue;
        if (msg.t === 'welcome') return new DeviceSession(sock, session, msg.device, api, msg.name ?? '');
        if (msg.t === 'refused') throw new Error(`refused: ${msg.reason}`);
        throw new Error('expected welcome');
      }
    } catch (e) {
      sock.close();
      throw e;
    }
  }

  /**
   * Calls the daemon API. A call past `timeoutMs` fails alone with `relay.timeout`: the
   * session and the stream go on, and its late reply is dropped. A call over 16 MiB fails with
   * `relay.too_large` and is not sent.
   */
  request<T = unknown>(method: string, path: string, body?: unknown, timeoutMs = 60_000): Promise<ApiResponse<T>> {
    return this.call<T>(method, path, body, timeoutMs, false);
  }

  private call<T>(
    method: string, path: string, body: unknown, timeoutMs: number, endOnTimeout: boolean,
  ): Promise<ApiResponse<T>> {
    if (this.ended) return Promise.reject(new Error('relay.closed'));
    const id = this.nextId++;
    const msg: DeviceMsg = { t: 'request', id, method, path, ...(body === undefined ? {} : { body }) };
    return new Promise((resolve, reject) => {
      const start = Date.now();
      let flushed = this.sock.flushed;
      const late = () => {
        const left = this.lastWire + timeoutMs - Date.now();
        if (endOnTimeout && this.lastWire > start && left > 0) {
          timer = setTimeout(late, left);
          return;
        }
        if (endOnTimeout && this.sock.flushed - flushed >= PROGRESS) {
          flushed = this.sock.flushed;
          timer = setTimeout(late, timeoutMs);
          return;
        }
        this.pending.delete(id);
        reject(new Error('relay.timeout'));
        if (endOnTimeout) this.close();
      };
      let timer = setTimeout(late, timeoutMs);
      this.pending.set(id, (r) => {
        this.pending.delete(id);
        clearTimeout(timer);
        resolve(r as ApiResponse<T>);
      });
      try {
        this.send(msg);
      } catch (e) {
        this.pending.delete(id);
        clearTimeout(timer);
        reject(e);
      }
    });
  }

  /**
   * Events after `after`, then every new one, through `onEvent`. This package speaks API 1:
   * a plain `subscribe`; it also starts the heartbeat.
   */
  subscribe(after: number): void {
    if (this.ended) return;
    this.send({ t: 'subscribe', after });
    this.keepAlive();
  }

  /** Checks the way to the daemon from time to time, and ends the session when it is broken. */
  keepAlive(): void {
    if (this.ended) return;
    if (this.heartbeat !== undefined) return;
    this.heartbeat = setInterval(this.check, HEARTBEAT_MS);
    globalThis.document?.addEventListener('visibilitychange', this.visibility);
  }

  close(): void {
    if (this.ended) return;
    this.end(false);
    this.sock.close();
  }

  private send(msg: DeviceMsg): void {
    for (const w of this.session.seal(msg)) this.sock.send(w);
  }

  private receive(wire: Uint8Array): void {
    if (this.ended) return;
    let msg: DaemonMsg | null;
    try {
      msg = this.session.open<DaemonMsg>(wire);
    } catch {
      this.sock.close();
      return;
    }
    this.lastWire = Date.now();
    if (!msg) return;
    if (msg.t === 'response') this.pending.get(msg.id)?.({ status: msg.status, body: msg.body });
    else if (msg.t === 'event') this.onEvent?.({ seq: msg.seq, data: msg.data });
    else if (msg.t === 'revoked') this.end(true);
    else if (msg.t === 'refused') {
      this.refused = msg.reason;
      this.sock.close();
    }
  }

  private end(revoked: boolean): void {
    if (this.ended) return;
    this.ended = true;
    clearInterval(this.heartbeat);
    globalThis.document?.removeEventListener('visibilitychange', this.visibility);
    this.revoked = this.revoked || revoked;
    for (const [, r] of this.pending) r({ status: 0, body: { rule: 'relay.closed' } });
    this.pending.clear();
    this.onEnd?.(this.revoked);
    if (revoked) this.sock.close();
  }
}
