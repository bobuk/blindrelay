// The primitives of Noise_*_25519_ChaChaPoly_BLAKE2s (Noise spec rev 34),
// from the audited @noble libraries: X25519, ChaCha20-Poly1305, BLAKE2s.
import { chacha20poly1305 } from '@noble/ciphers/chacha.js';
import { x25519 } from '@noble/curves/ed25519.js';
import { blake2s } from '@noble/hashes/blake2.js';
import { hmac } from '@noble/hashes/hmac.js';
import { randomBytes } from '@noble/hashes/utils.js';

export const DHLEN = 32;
export const HASHLEN = 32;

export interface KeyPair {
  priv: Uint8Array;
  pub: Uint8Array;
}

export function generateKeyPair(): KeyPair {
  return keyPairOf(randomBytes(32));
}

export function keyPairOf(priv: Uint8Array): KeyPair {
  return { priv, pub: x25519.getPublicKey(priv) };
}

export function dh(priv: Uint8Array, pub: Uint8Array): Uint8Array {
  return x25519.getSharedSecret(priv, pub);
}

export function hash(...parts: Uint8Array[]): Uint8Array {
  return blake2s(concat(...parts));
}

function hmacHash(key: Uint8Array, data: Uint8Array): Uint8Array {
  return hmac(blake2s, key, data);
}

/** HKDF of the Noise spec: two or three outputs of HASHLEN bytes. */
export function hkdf(ck: Uint8Array, ikm: Uint8Array, outputs: 2 | 3): Uint8Array[] {
  const temp = hmacHash(ck, ikm);
  const o1 = hmacHash(temp, Uint8Array.of(1));
  const o2 = hmacHash(temp, concat(o1, Uint8Array.of(2)));
  if (outputs === 2) return [o1, o2];
  return [o1, o2, hmacHash(temp, concat(o2, Uint8Array.of(3)))];
}

/** The ChaChaPoly nonce of Noise: 4 zero bytes, then n as 64-bit little-endian. */
function nonce(n: number): Uint8Array {
  const out = new Uint8Array(12);
  new DataView(out.buffer).setBigUint64(4, BigInt(n), true);
  return out;
}

export function encrypt(k: Uint8Array, n: number, ad: Uint8Array, pt: Uint8Array): Uint8Array {
  return chacha20poly1305(k, nonce(n), ad).encrypt(pt);
}

export function decrypt(k: Uint8Array, n: number, ad: Uint8Array, ct: Uint8Array): Uint8Array {
  return chacha20poly1305(k, nonce(n), ad).decrypt(ct);
}

export function concat(...parts: Uint8Array[]): Uint8Array {
  const out = new Uint8Array(parts.reduce((s, p) => s + p.length, 0));
  let at = 0;
  for (const p of parts) {
    out.set(p, at);
    at += p.length;
  }
  return out;
}

export { randomBytes };
