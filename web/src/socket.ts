// A WebSocket with an awaitable inbox of binary messages.

// The relay ends a channel over its message rate (200 a second), and a daemon ends one with more
// than 64 messages in its queue. A long message goes out in many, so it takes its time.
const BURST = 48;
const PER_SECOND = 100;
const PAUSE_MS = 100;

export class Socket {
  private inbox: Uint8Array[] = [];
  private waiters: ((m: Uint8Array | null) => void)[] = [];
  private closed = false;
  private queue: Uint8Array[] = [];
  private room = BURST;
  private filled = performance.now();
  private timer?: ReturnType<typeof setTimeout>;
  private sent = 0;
  onMessage: ((m: Uint8Array) => void) | null = null;
  onClose: (() => void) | null = null;

  private constructor(private readonly ws: WebSocket) {
    ws.binaryType = 'arraybuffer';
    ws.onmessage = (e) => {
      if (!(e.data instanceof ArrayBuffer)) return;
      const m = new Uint8Array(e.data);
      const w = this.waiters.shift();
      if (w) w(m);
      else if (this.onMessage) this.onMessage(m);
      else this.inbox.push(m);
    };
    ws.onclose = () => {
      this.closed = true;
      clearTimeout(this.timer);
      this.queue = [];
      for (const w of this.waiters.splice(0)) w(null);
      this.onClose?.();
    };
  }

  static open(url: string, timeoutMs = 10_000): Promise<Socket> {
    return new Promise((resolve, reject) => {
      const ws = new WebSocket(url);
      const timer = setTimeout(() => {
        ws.close();
        reject(new Error('relay.timeout'));
      }, timeoutMs);
      ws.onopen = () => {
        clearTimeout(timer);
        resolve(new Socket(ws));
      };
      ws.onerror = () => {
        clearTimeout(timer);
        reject(new Error('relay.unreachable'));
      };
    });
  }

  send(bytes: Uint8Array): void {
    if (this.closed) return;
    this.queue.push(bytes);
    this.flush();
  }

  /** Bytes that have left for the network: they grow while a long message goes out. */
  get flushed(): number {
    return this.sent - this.ws.bufferedAmount;
  }

  private flush(): void {
    const now = performance.now();
    this.room = Math.min(BURST, this.room + ((now - this.filled) * PER_SECOND) / 1000);
    this.filled = now;
    while (this.queue.length > 0 && this.room >= 1) {
      const next = this.queue.shift()!;
      this.ws.send(next);
      this.sent += next.length;
      this.room--;
    }
    if (this.queue.length === 0 || this.timer !== undefined) return;
    this.timer = setTimeout(() => {
      this.timer = undefined;
      this.flush();
    }, PAUSE_MS);
  }

  /** The next message, or an error when the socket closes or the wait runs out. */
  next(timeoutMs = 10_000): Promise<Uint8Array> {
    const queued = this.inbox.shift();
    if (queued) return Promise.resolve(queued);
    if (this.closed) return Promise.reject(new Error('relay.closed'));
    return new Promise((resolve, reject) => {
      const timer = setTimeout(() => reject(new Error('relay.timeout')), timeoutMs);
      this.waiters.push((m) => {
        clearTimeout(timer);
        if (m) resolve(m);
        else reject(new Error('relay.closed'));
      });
    });
  }

  /** Hands queued and later messages to a handler. */
  drain(handler: (m: Uint8Array) => void): void {
    this.onMessage = handler;
    for (const m of this.inbox.splice(0)) handler(m);
  }

  close(): void {
    this.ws.close();
  }
}
