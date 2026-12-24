// What the relay and the network between can see when a person pairs, opens a page and sends a form.
// Everything here is synthetic. Run it with `npm run test:bridge -- test/bridge-privacy.test.ts`.
//
// The proxy of the fixture records every byte between the relay and everybody else. The test undoes
// the masks of the WebSocket frames, proves that the record is whole, and looks in it and in the logs
// for the markers and the secrets in every form of `forms`.
import { randomBytes } from 'node:crypto';
import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import { afterAll, describe, expect, it } from 'vitest';
import { keyPairOf } from '../src/crypto.js';
import { TEXTS } from '../src/texts.js';
import { World, pairIn, prepared, shown, until, type Recorded } from './bridge-fixture.js';

const latin = (text: string) => Buffer.from(text, 'latin1');

/**
 * The part of a base64 text that some bytes alone decide, for each of the three places where they can
 * begin in a longer value: so a secret is found inside a longer value that is encoded as a whole.
 */
function base64Parts(bytes: Buffer, alphabet: 'base64' | 'base64url'): string[] {
  return [0, 1, 2].map((shift) => {
    const text = Buffer.concat([Buffer.alloc(shift), bytes]).toString(alphabet);
    return text.slice(Math.ceil((shift * 8) / 6), Math.floor(((shift + bytes.length) * 8) / 6));
  });
}

/** Every form in which a value could show up. */
function forms(value: Buffer): Buffer[] {
  const hex = value.toString('hex');
  const each = (f: (byte: number) => string, join = '') => [...value].map(f).join(join);
  const percent = (b: number) => `%${b.toString(16).padStart(2, '0')}`;
  const plain = (b: number) => /[A-Za-z0-9_.~-]/.test(String.fromCharCode(b));
  const mixed = each((b) => (plain(b) ? String.fromCharCode(b) : percent(b).toUpperCase()));
  const mixedLower = each((b) => (plain(b) ? String.fromCharCode(b) : percent(b)));
  const base64 = base64Parts(value, 'base64');
  const inUrl = base64.map((t) => t.replace(/\+/g, '%2B').replace(/\//g, '%2F'));
  const texts = [
    hex, hex.toUpperCase(), each((b) => b.toString(16).padStart(2, '0'), ' '), each((b) => b.toString(16).padStart(2, '0'), ':'),
    ...base64, ...base64Parts(value, 'base64url'), ...inUrl, ...inUrl.map((t) => t.replace(/%../g, (x) => x.toLowerCase())),
    each(percent), each(percent).toUpperCase(), mixed, mixedLower, mixed.replace(/%20/g, '+'), mixedLower.replace(/%20/g, '+'),
    // `{:?}` of bytes in Rust and JSON of an array.
    each(String, ', '), each(String, ','),
    // `{:?}` of a byte string in Rust.
    each((b) => (b >= 32 && b < 127 ? String.fromCharCode(b) : `\\x${b.toString(16).padStart(2, '0')}`)),
  ];
  const all = [value, Buffer.from(value.toString('latin1'), 'utf16le'), ...texts.map(latin)];
  return all.filter((form, i) => all.findIndex((other) => other.equals(form)) === i);
}

type Places = Record<string, Buffer>;

/** Where a value is, in any form. */
function find(value: Buffer, places: Places): string[] {
  const wanted = forms(value);
  return Object.entries(places).filter(([, bytes]) => wanted.some((form) => bytes.includes(form))).map(([name]) => name);
}

/** The payloads of the WebSocket frames of one direction, with the masks undone. */
function payloads(chunks: Buffer[]): { head: string; frames: Buffer[]; left: number } {
  const all = Buffer.concat(chunks);
  const end = all.indexOf('\r\n\r\n') + 4;
  const frames: Buffer[] = [];
  let at = end;
  while (at + 2 <= all.length) {
    let length = all[at + 1]! & 127;
    let start = at + 2;
    if (length === 126) (length = all.readUInt16BE(start), start += 2);
    else if (length === 127) (length = Number(all.readBigUInt64BE(start)), start += 8);
    const masked = (all[at + 1]! & 128) !== 0;
    const mask = masked ? all.subarray(start, start + 4) : null;
    if (masked) start += 4;
    if (start + length > all.length) break;
    const payload = Buffer.from(all.subarray(start, start + length));
    if (mask) for (let i = 0; i < length; i++) payload[i]! ^= mask[i % 4]!;
    // 1 text, 2 binary; the others are ping, pong and close.
    if ((all[at]! & 15) <= 2) frames.push(payload);
    at = start + length;
  }
  return { head: all.subarray(0, end).toString('latin1'), frames, left: all.length - at };
}

describe('the scan', () => {
  const secret = randomBytes(32);
  const around = (text: string | Buffer) => ({ place: Buffer.concat([randomBytes(50), Buffer.from(text as string), randomBytes(50)]) });

  it('finds a secret in every form, also inside a longer value', () => {
    for (const before of [0, 1, 2, 40]) {
      const longer = Buffer.concat([randomBytes(before), secret, randomBytes(9)]);
      const text = [
        longer, longer.toString('hex'), longer.toString('hex').toUpperCase(), longer.toString('base64'), longer.toString('base64url'),
        encodeURIComponent(longer.toString('base64')), encodeURIComponent(longer.toString('base64')).toLowerCase(),
        [...longer].map((b) => `%${b.toString(16).padStart(2, '0')}`).join(''), JSON.stringify([...longer]), `[${[...longer].join(', ')}]`,
      ];
      // The lower-case one is only for the escapes: the letters of base64 lose their case there.
      for (const [i, t] of text.entries()) if (i !== 6) expect(find(secret, around(t)), `form ${i} after ${before}`).toEqual(['place']);
    }
    const words = Buffer.from('a form & ß/+');
    for (const t of [encodeURIComponent(words.toString()), new URLSearchParams({ x: words.toString() }).toString(), words]) {
      expect(find(words, around(t))).toEqual(['place']);
    }
    expect(find(secret, around(randomBytes(32)))).toEqual([]);
  });

  it('undoes the mask of a frame', () => {
    const mask = randomBytes(4);
    const body = Buffer.from(secret).map((b, i) => b ^ mask[i % 4]!);
    const wire = Buffer.concat([latin('GET / HTTP/1.1\r\n\r\n'), Buffer.of(0x82, 0x80 | 32), mask, body]);
    expect(find(secret, { wire })).toEqual([]);
    expect(payloads([wire])).toMatchObject({ frames: [secret], left: 0 });
  });
});

describe.skipIf(!prepared)('the relay and the network', () => {
  let world: World;
  afterAll(() => world?.stop());

  it('see no page, no form, no code and no key', async () => {
    world = await World.start({ RUST_LOG: 'trace' });
    const mark = randomBytes(6).toString('hex');
    const pageMark = `Page ${mark}`;
    const formMark = `form & ß/${randomBytes(6).toString('hex')}`;
    const keyFile = join(world.folder, 'program.key');
    const program = await world.program(pageMark, { keyFile, env: { RUST_LOG: 'trace' } });
    const context = await world.browser('profile');
    const page = await context.newPage();
    const consoles: string[] = [];
    const addresses: string[] = [];
    context.on('console', (m) => consoles.push(m.text()));
    context.on('request', (r) => addresses.push(r.url()));
    await page.goto(world.url);
    const code = await program.code();
    await pairIn(page, code);

    // It works: the page came to the browser and the form to the program and back.
    const frame = await shown(page, pageMark);
    await frame.locator('input[name=text]').fill(formMark);
    await frame.locator('button').click();
    await frame.locator('#form').waitFor();
    expect(new URLSearchParams((await frame.locator('#form').textContent())!).get('text')).toBe(formMark);
    expect(program.saved).toBe(1);
    // A code that is refused gets into the log of the program as an error, and only as that.
    await pairIn(page, code);
    await page.locator('#pair-error', { hasText: TEXTS.pairFailed }).waitFor();
    await until(() => program.log.includes('unknown or used offer'), 'the refusal in the log');
    const deviceKey = Buffer.from(await page.evaluate(async () => {
      const db = await new Promise<IDBDatabase>((ok) => {
        const req = indexedDB.open('blindrelay');
        req.onsuccess = () => ok(req.result);
      });
      const req = db.transaction('settings').objectStore('settings').get('key');
      return [...await new Promise<Uint8Array>((ok) => {
        req.onsuccess = () => ok(req.result as Uint8Array);
      })];
    }));
    await context.close();
    await program.stop();

    // ---- The record is whole ----
    const { connections } = world.proxy;
    const of = (kind: string) => connections.filter((c) => c.kind === kind).map((c: Recorded) => ({ c, up: payloads(c.up), down: payloads(c.down) }));
    const devices = of('device');
    const daemons = of('daemon');
    const http = connections.filter((c) => c.kind === 'http');
    expect(daemons).toHaveLength(1);
    expect(devices.length).toBeGreaterThanOrEqual(3); // two pairings and a session
    expect(connections.filter((c) => c.kind === null && c.up.length > 0)).toEqual([]);
    expect(world.proxy.requests()).toContain('GET /.blindrelay/shell/shell.js');
    for (const { up, down } of [...devices, ...daemons]) {
      // Nothing is compressed, so a value would be there as it is; and every byte is in some frame.
      expect(down.head).toMatch(/^HTTP\/1\.1 101 /);
      expect(down.head).not.toMatch(/sec-websocket-extensions/i);
      expect([up.left, down.left]).toEqual([0, 0]);
      expect(up.frames.length).toBeGreaterThan(0);
    }
    // What the devices sent is what the daemon got, and the other way round: tag 5, channel, bytes.
    const data = (frames: Buffer[]) => frames.filter((f) => f[0] === 5).map((f) => f.subarray(5).toString('hex')).sort();
    const daemon = daemons[0]!;
    expect(data(daemon.down.frames)).toEqual(devices.flatMap((d) => d.up.frames.map((f) => f.toString('hex'))).sort());
    const toDevices = new Set(data(daemon.up.frames));
    for (const f of devices.flatMap((d) => d.down.frames)) expect(toDevices.has(f.toString('hex'))).toBe(true);
    // Both logs were on and had something to say.
    expect(world.serverLog).toContain('blindrelay listening on');
    expect(world.serverLog.length).toBeGreaterThan(1_000);

    const places: Places = {
      'service http up': Buffer.concat(http.flatMap((c) => c.up)),
      'service http down': Buffer.concat(http.flatMap((c) => c.down)),
      'device frames up': Buffer.concat(devices.flatMap((d) => d.up.frames)),
      'device frames down': Buffer.concat(devices.flatMap((d) => d.down.frames)),
      'daemon frames up': Buffer.concat(daemon.up.frames),
      'daemon frames down': Buffer.concat(daemon.down.frames),
      'every byte as it was': Buffer.concat(connections.flatMap((c) => [...c.up, ...c.down])),
      'upgrade requests': latin([...devices, ...daemons].map((d) => d.up.head + d.down.head).join('')),
      'relay log': Buffer.from(world.serverLog),
      'program log': Buffer.from(program.log),
      'browser console': Buffer.from(consoles.join('\n')),
      'browser addresses': Buffer.from(addresses.join('\n')),
    };
    const empty = Object.entries(places).filter(([name, bytes]) => bytes.length === 0 && name !== 'browser console');
    expect(empty).toEqual([]);

    // ---- The secrets ----
    const codeBytes = Buffer.from(code.slice(code.indexOf(':') + 1), 'base64url');
    const daemonKey = Buffer.from(readFileSync(keyFile, 'utf8'), 'hex');
    const publicKey = codeBytes.subarray(0, 32);
    const secrets = {
      'the mark of the page': Buffer.from(mark),
      'the text of the form': Buffer.from(formMark),
      'the pairing code': Buffer.from(code),
      'the bytes of the pairing code': codeBytes,
      'the offer and the secret': codeBytes.subarray(32, 72),
      'the pairing secret': codeBytes.subarray(40, 72),
      "the program's private key": daemonKey,
      "the device's private key": deviceKey,
    };
    // They are the real ones, so a scan for nothing cannot pass.
    expect(Buffer.from(keyPairOf(daemonKey).pub)).toEqual(publicKey);
    expect(deviceKey).toHaveLength(32);
    expect(program.lines.filter((l) => l.code === code)).toHaveLength(1);
    for (const [name, secret] of Object.entries(secrets)) expect(find(secret, places), name).toEqual([]);

    // ---- The exception ----
    // The relay gets the public key of the program in the Register frame: tag 2, key, MAC. The key is
    // not in the list above; nothing is cut out of the record for it, and no form of it has a secret
    // inside, so leaving it out cannot hide one.
    const register = daemon.up.frames.filter((f) => f[0] === 2);
    expect(register).toHaveLength(1);
    expect(register[0]!.subarray(1, 33)).toEqual(publicKey);
    expect(register[0]).toHaveLength(65);
    for (const [name, secret] of Object.entries(secrets)) {
      expect(secret.equals(publicKey), name).toBe(false);
      for (const form of forms(publicKey)) expect(forms(secret).some((s) => form.includes(s)), name).toBe(false);
    }
    // And it is nowhere else in the traffic, in any form.
    const others = daemon.up.frames.filter((f) => f !== register[0]);
    const rest = {
      up: Buffer.concat(others), down: places['daemon frames down']!, device: places['device frames up']!,
      http: places['service http up']!, heads: places['upgrade requests']!,
    };
    expect(find(publicKey, rest)).toEqual([]);
  }, 60_000);
});
