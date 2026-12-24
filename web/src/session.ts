// An encrypted session after the handshake, as crates/blindrelay/src/session.rs:
// a JSON message goes in chunks; each chunk starts with a flag byte
// (1 = more follows, 0 = last). Noise counts messages, so a replayed or
// reordered chunk fails to decrypt and the session ends.
import type { Transport } from './handshake.js';

const CHUNK = 65_535 - 16 - 1;
const EMPTY = new Uint8Array(0);
/** The largest message: the whole JSON text, with the envelope and any base64 in it. */
export const MAX_MESSAGE = 16 * 1024 * 1024;

export class Session {
  private partial: Uint8Array[] = [];
  private size = 0;

  constructor(private readonly t: Transport) {}

  get remote(): Uint8Array {
    return this.t.remote;
  }

  /** Throws `relay.too_large` before it encrypts anything, so the session can go on. */
  seal(msg: unknown): Uint8Array[] {
    const body = new TextEncoder().encode(JSON.stringify(msg));
    if (body.length > MAX_MESSAGE) throw new Error('relay.too_large');
    const out: Uint8Array[] = [];
    for (let at = 0; at === 0 || at < body.length; at += CHUNK) {
      const chunk = body.slice(at, at + CHUNK);
      const plain = new Uint8Array(chunk.length + 1);
      plain[0] = at + CHUNK < body.length ? 1 : 0;
      plain.set(chunk, 1);
      out.push(this.t.send.encryptWithAd(EMPTY, plain));
    }
    return out;
  }

  /** The message once its last chunk came; `null` before that. Throws on a bad wire. */
  open<T>(wire: Uint8Array): T | null {
    const plain = this.t.recv.decryptWithAd(EMPTY, wire);
    if (plain.length === 0) throw new Error('empty chunk');
    this.partial.push(plain.slice(1));
    this.size += plain.length - 1;
    if (this.size > MAX_MESSAGE) throw new Error('relay.too_large');
    if (plain[0] === 1) return null;
    const whole = new Uint8Array(this.size);
    let at = 0;
    for (const p of this.partial) {
      whole.set(p, at);
      at += p.length;
    }
    this.partial = [];
    this.size = 0;
    return JSON.parse(new TextDecoder().decode(whole)) as T;
  }
}
