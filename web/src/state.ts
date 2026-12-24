// CipherState and SymmetricState of the Noise spec (sections 5.1, 5.2).
import { concat, decrypt, encrypt, hash, hkdf, HASHLEN } from './crypto.js';

const EMPTY = new Uint8Array(0);

export class CipherState {
  private k: Uint8Array | null = null;
  private n = 0;

  initializeKey(key: Uint8Array | null): void {
    this.k = key ? key.slice(0, 32) : null;
    this.n = 0;
  }

  hasKey(): boolean {
    return this.k !== null;
  }

  encryptWithAd(ad: Uint8Array, pt: Uint8Array): Uint8Array {
    if (!this.k) return pt;
    return encrypt(this.k, this.n++, ad, pt);
  }

  decryptWithAd(ad: Uint8Array, ct: Uint8Array): Uint8Array {
    if (!this.k) return ct;
    const pt = decrypt(this.k, this.n, ad, ct);
    this.n++;
    return pt;
  }
}

export class SymmetricState {
  readonly cipher = new CipherState();
  ck: Uint8Array;
  h: Uint8Array;

  constructor(protocol: string) {
    const name = new TextEncoder().encode(protocol);
    if (name.length <= HASHLEN) {
      this.h = new Uint8Array(HASHLEN);
      this.h.set(name);
    } else {
      this.h = hash(name);
    }
    this.ck = this.h;
  }

  mixKey(ikm: Uint8Array): void {
    const [ck, k] = hkdf(this.ck, ikm, 2);
    this.ck = ck;
    this.cipher.initializeKey(k);
  }

  mixHash(data: Uint8Array): void {
    this.h = hash(this.h, data);
  }

  mixKeyAndHash(ikm: Uint8Array): void {
    const [ck, th, k] = hkdf(this.ck, ikm, 3);
    this.ck = ck;
    this.mixHash(th);
    this.cipher.initializeKey(k);
  }

  encryptAndHash(pt: Uint8Array): Uint8Array {
    const ct = this.cipher.encryptWithAd(this.h, pt);
    this.mixHash(ct);
    return ct;
  }

  decryptAndHash(ct: Uint8Array): Uint8Array {
    const pt = this.cipher.decryptWithAd(this.h, ct);
    this.mixHash(ct);
    return pt;
  }

  /** The two transport ciphers: [initiator → responder, responder → initiator]. */
  split(): [CipherState, CipherState] {
    const [k1, k2] = hkdf(this.ck, EMPTY, 2);
    const a = new CipherState();
    const b = new CipherState();
    a.initializeKey(k1);
    b.initializeKey(k2);
    return [a, b];
  }
}

export { concat };
