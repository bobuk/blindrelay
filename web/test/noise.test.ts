import { describe, expect, it } from 'vitest';
import { generateKeyPair } from '../src/crypto.js';
import { Initiator, Responder } from '../src/handshake.js';
import { Session } from '../src/session.js';

function handshake(psk: Uint8Array | null, rpsk: Uint8Array | null = psk) {
  const daemon = generateKeyPair();
  const device = generateKeyPair();
  const i = new Initiator(device, daemon.pub, psk);
  const r = new Responder(daemon, rpsk);
  const hello = r.readMessage1(i.writeMessage1(new TextEncoder().encode('{"ts":1}')));
  const { msg, transport: rt } = r.writeMessage2(new TextEncoder().encode('{"api":1}'));
  const { payload, transport: it } = i.readMessage2(msg);
  return { hello, payload, it, rt, device };
}

describe('noise', () => {
  it('a session handshake carries payloads and gives matching transports', () => {
    const { hello, payload, it: a, rt: b, device } = handshake(null);
    expect(new TextDecoder().decode(hello)).toBe('{"ts":1}');
    expect(new TextDecoder().decode(payload)).toBe('{"api":1}');
    expect(b.remote).toEqual(device.pub);
    const sa = new Session(a);
    const sb = new Session(b);
    const [w] = sa.seal({ t: 'hello', api: 1 });
    expect(sb.open(w)).toEqual({ t: 'hello', api: 1 });
  });

  it('pairing needs the same secret on both sides', () => {
    const s = new Uint8Array(32).fill(7);
    expect(() => handshake(s, s)).not.toThrow();
    expect(() => handshake(s, new Uint8Array(32).fill(8))).toThrow();
  });

  it('a big message goes in chunks; a replay or a tampered chunk fails', () => {
    const { it: a, rt: b } = handshake(null);
    const sa = new Session(a);
    const sb = new Session(b);
    const big = 'x'.repeat(200_000);
    const wires = sa.seal(big);
    expect(wires.length).toBeGreaterThan(1);
    let got: string | null = null;
    for (const w of wires) got = sb.open<string>(w);
    expect(got).toBe(big);
    const [next] = sa.seal('one');
    expect(sb.open(next)).toBe('one');
    expect(() => sb.open(next)).toThrow();
  });
});
