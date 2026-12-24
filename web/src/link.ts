// One computer's connection for the shell: it comes back by itself with the saved key, lets reads
// go on after a break, and never sends anything else twice.
import { BridgeError, httpRequest, type HttpRequest, type HttpResponse } from './bridge.js';
import type { DeviceSession } from './client.js';

/**
 * `refused`: the connection was made and then ended before the session began. The other side does
 * not say why, so it is never shown as a revocation. `revoked`: the daemon said so.
 */
export type LinkState = 'connecting' | 'connected' | 'lost' | 'refused' | 'revoked';

export type LinkSession = Pick<DeviceSession, 'request' | 'close' | 'keepAlive' | 'ended' | 'revoked' | 'onEnd'>;

const FIRST_DELAY_MS = 500;
const LAST_DELAY_MS = 15_000;
/** A session shorter than this does not make the next delay short again. */
const STEADY_MS = 10_000;
/** How long a request waits for the connection. */
export const WAIT_MS = 60_000;
/** How often a read is sent when each time the connection breaks under it. */
const READS = 5;
/** Requests at the same time. A big one goes alone: the queues on the way are short. */
const WIDTH = 6;
const BIG = 1024 * 1024;

export class Link {
  state: LinkState = 'connecting';
  onState: ((state: LinkState) => void) | null = null;
  private session: LinkSession | null = null;
  private stopped = false;
  private changed = new Set<() => void>();
  private wake: (() => void) | null = null;
  private busy = 0;
  private width = WIDTH;
  private turns: (() => void)[] = [];

  constructor(private readonly open: () => Promise<LinkSession>) {
    void this.run();
  }

  /** Ends the connection for good. */
  stop(): void {
    this.stopped = true;
    this.session?.close();
    this.wake?.();
    this.tell();
  }

  /** Tries now, for example when the network is back. */
  retry(): void {
    this.wake?.();
  }

  private async run(): Promise<void> {
    let delay = FIRST_DELAY_MS;
    while (!this.stopped) {
      try {
        const session = await this.open();
        const since = Date.now();
        if (this.stopped) return session.close();
        const ended = new Promise<boolean>((done) => {
          session.onEnd = done;
          if (session.ended) done(session.revoked);
        });
        session.keepAlive();
        this.session = session;
        this.set('connected');
        const revoked = await ended;
        this.session = null;
        if (revoked) {
          this.stopped = true;
          return this.set('revoked');
        }
        this.set('lost');
        if (Date.now() - since > STEADY_MS) delay = FIRST_DELAY_MS;
      } catch (e) {
        const why = e instanceof Error ? e.message : '';
        this.set(why === 'relay.closed' || why.startsWith('refused') ? 'refused' : 'lost');
      }
      if (this.stopped) return;
      await new Promise<void>((go) => {
        const timer = setTimeout(go, delay * (0.8 + Math.random() * 0.4));
        this.wake = () => {
          clearTimeout(timer);
          go();
        };
      });
      this.wake = null;
      delay = Math.min(delay * 2, LAST_DELAY_MS);
    }
  }

  private set(state: LinkState): void {
    this.state = state;
    this.tell();
    this.onState?.(state);
  }

  private tell(): void {
    for (const f of [...this.changed]) f();
  }

  /** The live session, or an error when none comes in time. */
  private ready(): Promise<LinkSession> {
    return new Promise((resolve, reject) => {
      const look = () => {
        const over = this.stopped ? (this.state === 'revoked' ? 'relay.revoked' : 'relay.offline') : null;
        if (!over && !(this.session && !this.session.ended)) return;
        clearTimeout(timer);
        this.changed.delete(look);
        if (over) reject(new BridgeError(over, 'not-sent'));
        else resolve(this.session!);
      };
      const timer = setTimeout(() => {
        this.changed.delete(look);
        reject(new BridgeError('relay.offline', 'not-sent'));
      }, WAIT_MS);
      this.changed.add(look);
      look();
    });
  }

  /**
   * One HTTP request, with no redirects. A read (GET, HEAD) that lost its connection is sent again
   * on the next one. Any other request that went out and got no answer fails with the outcome
   * `unknown`: it may have been handled, so only the person can decide to send it again.
   */
  async request(req: HttpRequest): Promise<HttpResponse> {
    const read = req.method === 'GET' || req.method === 'HEAD';
    const alone = req.body.length > BIG;
    for (let sent = 1; ; sent++) {
      await this.enter(alone);
      try {
        const session = await this.ready();
        const response = await httpRequest(session, req);
        this.width = Math.min(WIDTH, this.width + 1);
        return response;
      } catch (e) {
        if (!(e instanceof BridgeError) || e.rule !== 'relay.closed') throw e;
        // After a break one at a time: several big answers at once may be what broke it.
        this.width = 1;
        if (e.outcome === 'not-sent') sent--;
        else if (!read || sent >= READS) throw e;
      } finally {
        this.leave(alone);
      }
    }
  }

  private async enter(alone: boolean): Promise<void> {
    while (this.busy > 0 && this.busy + (alone ? WIDTH : 1) > this.width) {
      await new Promise<void>((go) => this.turns.push(go));
    }
    this.busy += alone ? WIDTH : 1;
  }

  private leave(alone: boolean): void {
    this.busy -= alone ? WIDTH : 1;
    for (const go of this.turns.splice(0)) go();
  }
}
