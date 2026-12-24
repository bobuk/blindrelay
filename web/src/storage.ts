// What the shell keeps in IndexedDB, which a browser keeps apart for every origin: the device's key
// and the paired computers. A pairing code is never kept.
import { generateKeyPair, keyPairOf, type KeyPair } from './crypto.js';

/** A paired computer. */
export interface Computer {
  /** The id the relay routes by. */
  id: string;
  /** Its public key, in hex. */
  key: string;
  relay: string;
  name: string;
  /** The computer said that it removed this device; only a new pairing changes it. */
  revoked: boolean;
}

export const DB = 'blindrelay';

function done<T>(req: IDBRequest<T>): Promise<T> {
  return new Promise((resolve, reject) => {
    req.onsuccess = () => resolve(req.result);
    req.onerror = () => reject(req.error);
  });
}

export class Storage {
  private constructor(private readonly db: IDBDatabase) {}

  static async open(): Promise<Storage> {
    const req = indexedDB.open(DB, 1);
    req.onupgradeneeded = () => {
      req.result.createObjectStore('computers', { keyPath: 'id' });
      req.result.createObjectStore('settings');
    };
    return new Storage(await done(req));
  }

  private store(name: 'computers' | 'settings', mode: IDBTransactionMode): IDBObjectStore {
    return this.db.transaction(name, mode).objectStore(name);
  }

  /** Ends when the change is on the disk's side of the transaction. */
  private async write(name: 'computers' | 'settings', change: (s: IDBObjectStore) => void): Promise<void> {
    const store = this.store(name, 'readwrite');
    change(store);
    await new Promise<void>((resolve, reject) => {
      store.transaction.oncomplete = () => resolve();
      store.transaction.onabort = () => reject(store.transaction.error);
    });
  }

  /** The key of this device, made at the first call. Two tabs at once get the same one. */
  async deviceKey(): Promise<KeyPair> {
    const fresh = generateKeyPair().priv;
    const store = this.store('settings', 'readwrite');
    const saved = (await done(store.get('key'))) as Uint8Array | undefined;
    if (!saved) await done(store.put(fresh, 'key'));
    return keyPairOf(saved ?? fresh);
  }

  computers(): Promise<Computer[]> {
    return done(this.store('computers', 'readonly').getAll() as IDBRequest<Computer[]>);
  }

  save(computer: Computer): Promise<void> {
    return this.write('computers', (s) => s.put(computer));
  }

  remove(id: string): Promise<void> {
    return this.write('computers', (s) => s.delete(id));
  }

  /** The computer a new tab opens. */
  async selected(): Promise<string | null> {
    return ((await done(this.store('settings', 'readonly').get('selected'))) as string | undefined) ?? null;
  }

  select(id: string): Promise<void> {
    return this.write('settings', (s) => s.put(id, 'selected'));
  }
}
