// What the browser and the privacy test run: the relay server with the built shell, started by the
// steps of the README, and the example program, both behind a proxy that records and can break
// every connection.
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { execFileSync } from 'node:child_process';
import { connect, createServer, type AddressInfo, type Server, type Socket } from 'node:net';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { chromium, type BrowserContext, type Frame, type Page } from 'playwright-core';
import { echoPath, startEcho, type Echo } from './echo-path.js';

export const root = resolve(import.meta.dirname, '../..');

/** True under `npm run test:bridge`, which builds everything first. There nothing is skipped. */
export const prepared = Boolean(process.env.BLINDRELAY_BRIDGE);

/** Splits a command as a shell does; the README has only words and double quotes. */
const words = (line: string) => [...line.matchAll(/"([^"]*)"|(\S+)/g)].map((m) => m[1] ?? m[2]!);

/** The commands under "Try it on this computer". */
export function localSteps(): string[][] {
  const readme = readFileSync(join(root, 'README.md'), 'utf8');
  const block = /### Try it on this computer\n[\s\S]*?```sh\n([\s\S]*?)```/.exec(readme)?.[1];
  if (!block) throw new Error('the README has no steps to try the bridge');
  return block.trim().split('\n').map(words);
}

/** The program and the arguments of a `cargo run` step. Its binary is built already. */
function cargoRun(what: string): { binary: string; args: string[] } {
  const step = localSteps().find((s) => s[0] === 'cargo' && s.includes(what));
  if (!step) throw new Error(`the README does not run ${what}`);
  const variable = what === 'bridge' ? 'BLINDRELAY_BRIDGE' : 'BLINDRELAY_SERVER';
  const given = process.env[variable];
  if (!given) throw new Error(`${variable} is not set: run this test with npm run test:bridge`);
  return { binary: echoPath(given, root), args: step.slice(step.indexOf('--') + 1) };
}

export type Kind = 'http' | 'device' | 'daemon';

/** One connection through the proxy, with every byte of it. */
export interface Recorded {
  kind: Kind | null;
  up: Buffer[];
  down: Buffer[];
}

/** A TCP proxy in front of the relay. */
export class Proxy {
  readonly connections: (Recorded & { client: Socket; held: Buffer[] })[] = [];
  /** Takes no new connection of a device. */
  down = false;
  private holding = false;
  private constructor(private readonly server: Server) {}

  static async start(target: () => number): Promise<Proxy> {
    const server = createServer((client) => proxy.accept(client, target()));
    const proxy = new Proxy(server);
    await new Promise<void>((ok) => server.listen(0, '127.0.0.1', ok));
    return proxy;
  }

  get port(): number {
    return (this.server.address() as AddressInfo).port;
  }

  private accept(client: Socket, port: number): void {
    const c = { kind: null as Kind | null, up: [] as Buffer[], down: [] as Buffer[], client, held: [] as Buffer[] };
    this.connections.push(c);
    const server = connect(port, '127.0.0.1');
    client.on('data', (d) => {
      c.kind ??= /^GET \/v1\/(device|daemon)\b/.exec(d.toString('latin1'))?.[1] as Kind ?? 'http';
      if (this.down && c.kind === 'device') return void client.destroy();
      c.up.push(d);
      server.write(d);
    });
    server.on('data', (d) => {
      if (this.holding && c.kind === 'device') return void c.held.push(d);
      c.down.push(d);
      client.write(d);
    });
    for (const [a, b] of [[client, server], [server, client]] as const) {
      a.on('close', () => b.destroy());
      a.on('error', () => b.destroy());
    }
  }

  /** Answers to devices wait here; what devices send goes on. */
  hold(): void {
    this.holding = true;
  }

  release(): void {
    this.holding = false;
    for (const c of this.connections) for (const d of c.held.splice(0)) (c.down.push(d), c.client.write(d));
  }

  /** Ends the connections of all devices. Answers that wait are lost. */
  cut(): void {
    this.holding = false;
    for (const c of this.connections) if (c.kind === 'device') (c.held.splice(0), c.client.destroy());
  }

  count(kind: Kind): number {
    return this.connections.filter((c) => c.kind === kind).length;
  }

  /** `GET /path` of every HTTP request to the server of the shell, WebSockets too. */
  requests(): string[] {
    return this.connections.flatMap((c) =>
      [...Buffer.concat(c.up).toString('latin1').matchAll(/^([A-Z]+ \S+) HTTP\/1\.1\r$/gm)].map((m) => m[1]!));
  }

  stop(): void {
    this.server.close();
    for (const c of this.connections) c.client.destroy();
  }
}

/** The example program. */
export class Program {
  readonly lines: Record<string, unknown>[] = [];
  log = '';
  private child!: Echo;
  private closed!: Promise<unknown>;
  private constructor(readonly name: string) {}

  static async start(name: string, relay: string, options: { keyFile?: string; env?: NodeJS.ProcessEnv } = {}): Promise<Program> {
    const program = new Program(name);
    const { binary, args: given } = cargoRun('bridge');
    const args = given.map((a) => (a.startsWith('ws://') ? relay : a));
    args[args.indexOf('--name') + 1] = name;
    if (options.keyFile) args.push('--key-file', options.keyFile);
    const started = await startEcho(binary, {
      args, env: options.env,
      line: (l) => program.lines.push(JSON.parse(l) as Record<string, unknown>),
      log: (text) => {
        program.log += text;
      },
    });
    program.child = started.child;
    program.closed = new Promise((ok) => started.child.once('close', ok));
    return program;
  }

  /** Gives a command and waits for the line that answers it. */
  private async say<T>(command: string, key: string): Promise<T> {
    const before = this.lines.length;
    this.child.stdin.write(`${command}\n`);
    return until(() => this.lines.slice(before).find((l) => key in l)?.[key] as T | undefined, command);
  }

  code(): Promise<string> {
    return this.say('pair', 'code');
  }

  devices(): Promise<{ id: string; name: string; revoked: boolean }[]> {
    return this.say('devices', 'devices');
  }

  revoke(id: string): Promise<boolean> {
    return this.say(`revoke ${id}`, 'revoked');
  }

  /** How many times the form was handled. */
  get saved(): number {
    return this.lines.filter((l) => 'saved' in l).length;
  }

  async stop(): Promise<void> {
    this.child.stdin.end();
    await this.closed;
  }
}

/** Words of the second host: they show that every default can be replaced. */
export const OTHER_TEXTS = { title: 'Fictional notes', pairTitle: 'Connect the fictional notes' };

export class World {
  readonly folder = mkdtempSync(join(tmpdir(), 'blindrelay-bridge-'));
  readonly programs: Program[] = [];
  serverLog = '';
  proxy!: Proxy;
  private server!: Echo;
  private port = 0;

  /** The documented steps, on free ports, with a second host for the other words. */
  static async start(env: NodeJS.ProcessEnv = {}): Promise<World> {
    const world = new World();
    const config = join(world.folder, 'bridge.json');
    writeFileSync(config, JSON.stringify({ prefix: 'bridge1', texts: OTHER_TEXTS }));
    const other = join(world.folder, 'other');
    execFileSync('npm', ['run', '--silent', 'build:bridge', '--', '--config', config, '--out', other], { cwd: root });
    const { binary, args: given } = cargoRun('blindrelay-server');
    const args = given.map((a) => (a === '127.0.0.1:7373' ? '127.0.0.1:0' : a.replace('=dist/', `=${root}/dist/`)));
    args.push('--app', `localhost=${other}`, '--connects-per-minute', '600');
    const started = await startEcho(binary, {
      args, env,
      line: (l) => {
        world.serverLog += `${l}\n`;
        world.port ||= Number(/listening on 127\.0\.0\.1:(\d+)/.exec(l)?.[1] ?? 0);
      },
      log: (text) => {
        world.serverLog += text;
      },
    });
    world.server = started.child;
    await until(() => world.port || undefined, 'the port of the relay');
    world.proxy = await Proxy.start(() => world.port);
    return world;
  }

  get url(): string {
    return `http://127.0.0.1:${this.proxy.port}/`;
  }

  /** The same server by another host name: another origin with its own shell. */
  get otherUrl(): string {
    return `http://localhost:${this.proxy.port}/`;
  }

  get relay(): string {
    return `ws://127.0.0.1:${this.proxy.port}`;
  }

  async program(name: string, options?: { keyFile?: string; env?: NodeJS.ProcessEnv }): Promise<Program> {
    const program = await Program.start(name, this.relay, options);
    this.programs.push(program);
    return program;
  }

  async browser(profile: string): Promise<BrowserContext> {
    const context = await chromium.launchPersistentContext(join(this.folder, profile), { viewport: { width: 390, height: 780 } });
    context.setDefaultTimeout(10_000);
    return context;
  }

  async stop(): Promise<void> {
    await Promise.all(this.programs.map((p) => p.stop().catch(() => undefined)));
    this.proxy?.stop();
    this.server?.kill();
    rmSync(this.folder, { recursive: true, force: true });
  }
}

/** Waits until `f` gives something, at most ten seconds. */
export async function until<T>(f: () => T | undefined | null | false | Promise<T | undefined | null | false>, what: string): Promise<T> {
  const end = Date.now() + 10_000;
  for (;;) {
    const got = await f();
    if (got) return got;
    if (Date.now() > end) throw new Error(`it never came: ${what}`);
    await new Promise((go) => setTimeout(go, 20));
  }
}

/** Opens an address in a frame and waits for its page: the first thing there is the gate. */
export async function visit(frame: Frame, query: string): Promise<void> {
  await frame.evaluate((to) => location.assign(to), `/about?${query}`);
  await frame.locator('#query', { hasText: query }).waitFor({ state: 'attached' });
}

/** Pairs with a code as a person does. */
export async function pairIn(page: Page, code: string, device = 'Test phone'): Promise<void> {
  if (await page.locator('#add').isVisible() && !(await page.locator('#pair').isVisible())) await page.locator('#add').click();
  await page.locator('#code').fill(code);
  await page.locator('#device').fill(device);
  await page.locator('#submit').click();
}

/** The frame of the selected computer, when its page has this heading. */
export async function shown(page: Page, name: string): Promise<Frame> {
  await page.frameLocator('iframe:not([hidden])').locator('h1', { hasText: name }).waitFor();
  const frame = await (await page.locator('iframe:not([hidden])').elementHandle())!.contentFrame();
  return frame!;
}
