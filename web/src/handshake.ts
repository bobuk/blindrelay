// The two handshakes of blindrelay (Rust side: crates/blindrelay/src/noise.rs):
//   pairing  Noise_IKpsk2_25519_ChaChaPoly_BLAKE2s   (psk = the one-time secret of the code)
//   session  Noise_IK_25519_ChaChaPoly_BLAKE2s
// IK:  <- s   ...   -> e, es, s, ss   <- e, ee, se (, psk)
import { concat, dh, DHLEN, generateKeyPair, type KeyPair } from './crypto.js';
import { CipherState, SymmetricState } from './state.js';

export const PAIR = 'Noise_IKpsk2_25519_ChaChaPoly_BLAKE2s';
export const SESSION = 'Noise_IK_25519_ChaChaPoly_BLAKE2s';
const TAG = 16;

/** Transport ciphers after a handshake. */
export interface Transport {
  send: CipherState;
  recv: CipherState;
  remote: Uint8Array;
}

/** The device (initiator) side. */
export class Initiator {
  private readonly ss: SymmetricState;
  private readonly e: KeyPair;

  constructor(
    private readonly s: KeyPair,
    private readonly rs: Uint8Array,
    private readonly psk: Uint8Array | null,
    e: KeyPair = generateKeyPair(),
  ) {
    this.ss = new SymmetricState(psk ? PAIR : SESSION);
    this.e = e;
    this.ss.mixHash(new Uint8Array(0)); // empty prologue
    this.ss.mixHash(rs); // <- s
  }

  /** -> e, es, s, ss, payload */
  writeMessage1(payload: Uint8Array): Uint8Array {
    const ss = this.ss;
    ss.mixHash(this.e.pub);
    if (this.psk) ss.mixKey(this.e.pub);
    ss.mixKey(dh(this.e.priv, this.rs));
    const s = ss.encryptAndHash(this.s.pub);
    ss.mixKey(dh(this.s.priv, this.rs));
    return concat(this.e.pub, s, ss.encryptAndHash(payload));
  }

  /** <- e, ee, se (, psk), payload; then the transport. */
  readMessage2(msg: Uint8Array): { payload: Uint8Array; transport: Transport } {
    const ss = this.ss;
    if (msg.length < DHLEN + TAG) throw new Error('short handshake message');
    const re = msg.slice(0, DHLEN);
    ss.mixHash(re);
    if (this.psk) ss.mixKey(re);
    ss.mixKey(dh(this.e.priv, re));
    ss.mixKey(dh(this.s.priv, re));
    if (this.psk) ss.mixKeyAndHash(this.psk);
    const payload = ss.decryptAndHash(msg.slice(DHLEN));
    const [send, recv] = ss.split();
    return { payload, transport: { send, recv, remote: this.rs } };
  }
}

/** The daemon (responder) side; the daemon is Rust, this one serves tests. */
export class Responder {
  private readonly ss: SymmetricState;
  private re: Uint8Array = new Uint8Array(0);
  private rsKey: Uint8Array = new Uint8Array(0);

  constructor(
    private readonly s: KeyPair,
    private readonly psk: Uint8Array | null,
    private readonly e: KeyPair = generateKeyPair(),
  ) {
    this.ss = new SymmetricState(psk ? PAIR : SESSION);
    this.ss.mixHash(new Uint8Array(0));
    this.ss.mixHash(s.pub);
  }

  readMessage1(msg: Uint8Array): Uint8Array {
    const ss = this.ss;
    this.re = msg.slice(0, DHLEN);
    ss.mixHash(this.re);
    if (this.psk) ss.mixKey(this.re);
    ss.mixKey(dh(this.s.priv, this.re));
    this.rsKey = ss.decryptAndHash(msg.slice(DHLEN, DHLEN * 2 + TAG));
    ss.mixKey(dh(this.s.priv, this.rsKey));
    return ss.decryptAndHash(msg.slice(DHLEN * 2 + TAG));
  }

  writeMessage2(payload: Uint8Array): { msg: Uint8Array; transport: Transport } {
    const ss = this.ss;
    ss.mixHash(this.e.pub);
    if (this.psk) ss.mixKey(this.e.pub);
    ss.mixKey(dh(this.e.priv, this.re));
    ss.mixKey(dh(this.e.priv, this.rsKey));
    if (this.psk) ss.mixKeyAndHash(this.psk);
    const msg = concat(this.e.pub, ss.encryptAndHash(payload));
    const [recv, send] = ss.split();
    return { msg, transport: { send, recv, remote: this.rsKey } };
  }
}
