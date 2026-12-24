// A WebSocket with an awaitable inbox of binary messages.

export class Socket {
  private inbox: Uint8Array[] = [];
  private waiters: ((m: Uint8Array | null) => void)[] = [];
  private closed = false;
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
    if (!this.closed) this.ws.send(bytes);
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
