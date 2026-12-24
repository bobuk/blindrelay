// The pairing code (crates/blindrelay/src/pairing.rs): the product's prefix, a colon and
// URL-safe base64 (no padding) of daemon key (32) | offer (8) | secret (32) | relay URL.
import { sha256 } from '@noble/hashes/sha2.js';
import { bytesToHex } from '@noble/hashes/utils.js';

export interface PairingCode {
  daemon: Uint8Array;
  offer: Uint8Array;
  secret: Uint8Array;
  relay: string;
}

/** Reads a code of the product with this prefix; the code of another product is refused. */
export function parseCode(prefix: string, text: string): PairingCode {
  const clean = text.replace(/\s+/g, '');
  if (!clean.startsWith(`${prefix}:`)) throw new Error('code.prefix');
  let bytes: Uint8Array;
  try {
    bytes = fromBase64Url(clean.slice(prefix.length + 1));
  } catch {
    throw new Error('code.base64');
  }
  if (bytes.length < 72) throw new Error('code.short');
  return {
    daemon: bytes.slice(0, 32),
    offer: bytes.slice(32, 40),
    secret: bytes.slice(40, 72),
    relay: new TextDecoder('utf-8', { fatal: true }).decode(bytes.slice(72)),
  };
}

/** The id the relay routes a daemon by: hex of the first 16 bytes of SHA-256 of its key. */
export function daemonId(key: Uint8Array): string {
  return bytesToHex(sha256(key).slice(0, 16));
}

/** The relay URL of a host: a bare host means wss://host. */
export function relayUrl(host: string): string {
  const h = host.replace(/\/+$/, '');
  return h.includes('://') ? h : `wss://${h}`;
}

export function fromBase64Url(s: string): Uint8Array {
  if (!/^[A-Za-z0-9_-]*$/.test(s)) throw new Error('not base64url');
  const b64 = s.replace(/-/g, '+').replace(/_/g, '/') + '='.repeat((4 - (s.length % 4)) % 4);
  const bin = atob(b64);
  return Uint8Array.from(bin, (c) => c.charCodeAt(0));
}

export function toBase64Url(bytes: Uint8Array): string {
  let bin = '';
  for (const b of bytes) bin += String.fromCharCode(b);
  return btoa(bin).replace(/\+/g, '-').replace(/\//g, '_').replace(/=+$/, '');
}
