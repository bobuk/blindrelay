import { describe, expect, it } from 'vitest';
import { daemonId, fromBase64Url, parseCode, relayUrl, toBase64Url } from '../src/code.js';

describe('pairing code', () => {
  it('reads a code of its product and ignores line breaks', () => {
    const relay = new TextEncoder().encode('wss://relay.example');
    const bytes = new Uint8Array(72 + relay.length);
    bytes.fill(5, 0, 32);
    bytes.fill(6, 32, 40);
    bytes.fill(7, 40, 72);
    bytes.set(relay, 72);
    const text = `notes1:${toBase64Url(bytes)}`;
    const c = parseCode('notes1', `${text.slice(0, 20)}\n${text.slice(20)}`);
    expect(c.relay).toBe('wss://relay.example');
    expect(c.offer).toEqual(new Uint8Array(8).fill(6));
    expect(daemonId(c.daemon)).toMatch(/^[0-9a-f]{32}$/);
    expect(() => parseCode('other1', text)).toThrow('code.prefix');
    expect(() => parseCode('notes', text)).toThrow('code.prefix');
  });

  it('says why a code is wrong', () => {
    expect(() => parseCode('notes1', 'xx')).toThrow('code.prefix');
    expect(() => parseCode('notes1', 'notes1:AAAA')).toThrow('code.short');
    expect(() => parseCode('notes1', 'notes1:!!')).toThrow('code.base64');
    expect(() => fromBase64Url('a+b')).toThrow();
  });

  it('a bare relay host means wss', () => {
    expect(relayUrl('relay.example/')).toBe('wss://relay.example');
    expect(relayUrl('ws://127.0.0.1:9')).toBe('ws://127.0.0.1:9');
  });
});
