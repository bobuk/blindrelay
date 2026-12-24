// The shell in a real Chromium with the real relay and two example programs. Run it with
// `npm run test:bridge -- test/bridge-browser.test.ts`.
import { join } from 'node:path';
import type { BrowserContext, Frame, Page } from 'playwright-core';
import { afterAll, afterEach, beforeAll, describe, expect, it } from 'vitest';
import { TEXTS } from '../src/texts.js';
import { OTHER_TEXTS, World, pairIn, prepared, shown, until, visit, type Program } from './bridge-fixture.js';

const HOME = '/.blindrelay/';
/** Everything the server of the shell may ever be asked for. The first address is typed by a person. */
const SHELL = /^GET (\/|\/\.blindrelay\/|\/\.blindrelay\/shell\/(shell\.js|style\.css|config\.json)|\/\.blindrelay-sw\.js|\/v1\/daemon|\/v1\/device\/[0-9a-f]{32})$/;
const wait = (ms: number) => new Promise((go) => setTimeout(go, ms));

describe.skipIf(!prepared)('the shell in Chromium', () => {
  let world: World;
  let red: Program;
  let blue: Program;
  let context: BrowserContext;
  let page: Page;

  const status = () => page.locator('#status').getAttribute('data-state');
  const select = (name: string) => page.locator('#computers button', { hasText: name }).click();
  const error = (frame: Frame, text: keyof typeof TEXTS) =>
    frame.locator(`#blindrelay-error[data-text=${text}]`).waitFor().then(() => frame.locator('#blindrelay-error').textContent());
  async function stopWorker(): Promise<void> {
    const cdp = await context.newCDPSession(page);
    await cdp.send('ServiceWorker.enable');
    await cdp.send('ServiceWorker.stopAllWorkers');
    await cdp.detach();
  }

  beforeAll(async () => {
    world = await World.start();
    [red, blue] = await Promise.all([
      world.program('Red'), world.program('Blue', { keyFile: join(world.folder, 'blue.key') }),
    ]);
    context = await world.browser('profile');
    page = await context.newPage();
  }, 60_000);

  afterAll(async () => {
    await context?.close();
    await world?.stop();
  }, 30_000);

  // In every test: nothing the program's pages ask for reaches the server of the shell.
  afterEach(() => {
    expect(world.proxy.requests().filter((r) => !SHELL.test(r))).toEqual([]);
  });

  it('pairs two computers and shows the pages of the selected one', async () => {
    await page.goto(world.url);
    await page.locator('h1', { hasText: TEXTS.pairTitle }).waitFor();
    expect(await page.title()).toBe(TEXTS.title);
    await pairIn(page, 'bridge1:nonsense');
    await page.locator('#pair-error', { hasText: TEXTS.badCode }).waitFor();
    const code = await red.code();
    await pairIn(page, code);
    await shown(page, 'Red');
    await pairIn(page, await blue.code());
    await shown(page, 'Blue');
    expect(await page.locator('#computers button').allTextContents()).toEqual(expect.arrayContaining(['Red', 'Blue']));
    await until(async () => (await status()) === 'connected', 'the state');
    await page.locator('#status', { hasText: TEXTS.connected }).waitFor();

    // The used code is refused, and it is nowhere in the browser.
    await pairIn(page, code);
    await page.locator('#pair-error', { hasText: TEXTS.pairFailed }).waitFor();
    await page.locator('#cancel').click();
    expect(await page.locator('#code').inputValue()).toBe('');
    const kept = await page.evaluate(async () => {
      const db = await new Promise<IDBDatabase>((ok) => {
        const req = indexedDB.open('blindrelay');
        req.onsuccess = () => ok(req.result);
      });
      const all = [...db.objectStoreNames].map((name) => new Promise((ok) => {
        const req = db.transaction(name).objectStore(name).getAll();
        req.onsuccess = () => ok(req.result);
      }));
      const stores = await Promise.all(all);
      db.close();
      return JSON.stringify([stores, { ...localStorage }, { ...sessionStorage }, location.href, history.length && history.state]);
    });
    expect(kept).toContain('Red');
    expect(kept).not.toContain(code.slice('bridge1:'.length, 80));
    expect(new URL(page.url()).pathname).toBe(HOME);
  }, 60_000);

  it('loads everything a page has and follows its links, forms and redirects', async () => {
    await select('Red');
    let frame = await shown(page, 'Red');
    expect(await frame.evaluate(() => getComputedStyle(document.body).color)).toBe('rgb(31, 111, 92)');
    expect(await frame.locator('#script').textContent()).toBe('The script works.');
    await until(() => frame.locator('img').evaluate((i: HTMLImageElement) => i.naturalWidth === 16), 'the image');
    const path = () => frame.evaluate(() => location.pathname + location.search);
    expect(await path()).toBe('/');
    await frame.locator('#about').click();
    await frame.locator('#query', { hasText: 'from=home' }).waitFor();
    expect(await path()).toBe('/about?from=home');
    await frame.locator('#home').click();
    await frame.locator('#old').click();
    await frame.locator('#query', { hasText: 'from=old' }).waitFor();
    expect(await path()).toBe('/about?from=old');
    await frame.evaluate(() => history.back());
    await frame.locator('#script', { hasText: 'works' }).waitFor();
    await frame.locator('#outside').click();
    expect(await error(frame, 'redirect')).toBe(TEXTS.redirect);
    await frame.locator('a[href="/"]').click();
    await frame.locator('input[name=text]').fill('a & b = ж');
    await frame.locator('button').click();
    await frame.locator('#form').waitFor();
    expect(await frame.locator('#form').textContent()).toBe('text=a+%26+b+%3D+%D0%B6');
    expect(await path()).toBe('/save');
    expect(red.saved).toBe(1);
    frame = await shown(page, 'Red');
    expect(new URL(page.url()).pathname).toBe(HOME);
  }, 60_000);

  it('keeps a page on its computer when another one is selected', async () => {
    await select('Red');
    const redFrame = await shown(page, 'Red');
    await visit(redFrame, 'from=red');
    await select('Blue');
    const blueFrame = await shown(page, 'Blue');
    // Now both have the same address, and in a second tab too.
    await visit(blueFrame, 'from=red');
    const tab = await context.newPage();
    await tab.goto(world.url);
    const third = await shown(tab, 'Blue');
    await visit(third, 'from=red');
    await Promise.all([redFrame, blueFrame, third].map((f) => f.evaluate(() => document.querySelector<HTMLElement>('#home')!.click())));
    const names = [redFrame, blueFrame, third].map(async (f) => {
      await f.locator('#about').waitFor({ state: 'attached' });
      return [await f.locator('h1').textContent(), await f.evaluate(() => fetch('/about').then((r) => r.text()))];
    });
    const [a, b, c] = await Promise.all(names);
    expect([a![0], b![0], c![0]]).toEqual(['Red', 'Blue', 'Blue']);
    expect(a![1]).toContain('<h1>Red</h1>');
    expect(b![1]).toContain('<h1>Blue</h1>');
    await tab.close();

    // A link to a new tab opens from the computer of its page, not from the selected one.
    await visit(redFrame, 'only=red');
    const opened = context.waitForEvent('page');
    await redFrame.evaluate(() => {
      const link = Object.assign(document.createElement('a'), { href: '/about?from=tab', target: '_blank', rel: 'noopener' });
      document.body.append(link);
      link.click();
    });
    const fresh = await opened;
    const inTab = await shown(fresh, 'Red');
    expect(await inTab.locator('#query').textContent()).toBe('from=tab');
    expect(new URL(fresh.url()).pathname).toBe(HOME);
    await fresh.close();
  }, 60_000);

  it('closes the ways around the service worker', async () => {
    await select('Red');
    const frame = await shown(page, 'Red');
    const got = await frame.evaluate(async () => {
      const status = (path: string, init?: RequestInit) => fetch(path, init).then((r) => r.status);
      const socket = await new Promise((ok) => {
        try {
          const ws = new WebSocket(`ws://${location.host}/v1/leak-socket`);
          ws.onopen = () => ok('open');
          ws.onerror = () => ok('error');
        } catch {
          ok('refused');
        }
      });
      for (const attribute of ['', 'allow-scripts']) {
        const inner = document.createElement('iframe');
        if (attribute) inner.setAttribute('sandbox', attribute);
        inner.src = '/leak-frame';
        document.body.append(inner);
      }
      const worker = await navigator.serviceWorker.register('/leak-worker.js').then(() => 'taken', () => 'refused');
      const manual = await fetch('/old', { redirect: 'manual' });
      return {
        socket, worker, manual: manual.type,
        failing: await fetch('/old', { redirect: 'error' }).then(() => 'answer', () => 'error'),
        outside: await status('/outside'),
        spoofed: await status('/', { headers: { 'x-forwarded-for': '10.0.0.1' } }),
        own: await status('/.blindrelay/http'),
        missing: await status('/leak-nothing'),
      };
    });
    expect(got).toEqual({
      socket: expect.stringMatching(/error|refused/), worker: 'refused', manual: 'opaqueredirect', failing: 'error',
      outside: 502, spoofed: 400, own: 404, missing: 404,
    });
    await wait(300);
  }, 60_000);

  it('keeps the key and the computers in the profile, and apart from another origin', async () => {
    await select('Blue');
    const before = await blue.devices();
    await context.close();
    context = await world.browser('profile');
    page = await context.newPage();
    await page.goto(world.url);
    // The last selected one opens by itself, with the key of before: it is the same device.
    const frame = await shown(page, 'Blue');
    expect(await frame.locator('p').first().textContent()).toBe('Hello, Test phone.');
    expect(await page.locator('#computers button').count()).toBe(2);
    expect(await blue.devices()).toEqual(before);

    const other = await context.newPage();
    await other.goto(world.otherUrl);
    await other.locator('h1', { hasText: OTHER_TEXTS.pairTitle }).waitFor();
    expect(await other.title()).toBe(OTHER_TEXTS.title);
    expect(await other.locator('#submit').textContent()).toBe(TEXTS.pair);
    expect(await other.locator('#computers button').count()).toBe(0);
    await other.close();
  }, 60_000);

  it('says that the connection is lost, comes back and goes on with a read', async () => {
    const frame = await shown(page, 'Blue');
    world.proxy.down = true;
    world.proxy.cut();
    await page.locator('#status', { hasText: TEXTS.lost }).waitFor();
    await frame.locator('#about').click();
    await wait(500);
    expect(await frame.locator('#query').count()).toBe(0);
    world.proxy.down = false;
    await frame.locator('#query', { hasText: 'from=home' }).waitFor({ timeout: 20_000 });
    expect(await status()).toBe('connected');

    // A read whose answer was lost is asked again.
    world.proxy.hold();
    const read = frame.evaluate(() => fetch('/logo.png').then(async (r) => (await r.arrayBuffer()).byteLength));
    await wait(300);
    world.proxy.cut();
    expect(await read).toBe(93);
  }, 60_000);

  it('never sends a form again when its answer is lost', async () => {
    const frame = await shown(page, 'Blue');
    await frame.locator('#home').click();
    const before = blue.saved;
    await frame.locator('input[name=text]').fill('once');
    world.proxy.hold();
    await frame.locator('button').click();
    await until(() => blue.saved === before + 1, 'the form');
    world.proxy.cut();
    expect(await error(frame, 'unknown')).toContain('It may have succeeded');
    await page.locator('#notice', { hasText: TEXTS.unknown }).waitFor();
    await page.locator('#notice button').click();
    await until(async () => (await status()) === 'connected', 'the connection');
    // A reload of the page is a read, not the form.
    await frame.evaluate(() => location.reload());
    await wait(1_500);
    expect(blue.saved).toBe(before + 1);
  }, 60_000);

  it('goes on when the browser stops the worker, and nothing leaks', async () => {
    const frame = await shown(page, 'Blue');
    await visit(frame, 'x=1');
    await frame.locator('#home').click();
    await frame.locator('#about').waitFor();
    await stopWorker();
    await frame.locator('#about').click();
    await frame.locator('#query', { hasText: 'from=home' }).waitFor();
    await stopWorker();
    expect(await frame.evaluate(() => fetch('/style.css').then((r) => r.status))).toBe(200);

    // The browser gives the request to the new worker again. The program must see it once.
    const before = blue.saved;
    world.proxy.hold();
    const post = frame.evaluate(() => fetch('/save', { method: 'POST', body: 'x=1' }).then((r) => r.text(), String));
    await until(() => blue.saved === before + 1, 'the request');
    await stopWorker();
    await wait(500);
    world.proxy.release();
    expect(await post).toContain('x=1');
    expect(blue.saved).toBe(before + 1);

    // While a page is on its way.
    world.proxy.hold();
    await frame.locator('#home').click();
    await wait(300);
    await stopWorker();
    world.proxy.release();
    await frame.locator('#about').waitFor();

    // While a form is on its way.
    world.proxy.hold();
    await frame.locator('input[name=text]').fill('slow');
    await frame.locator('button').click();
    await until(() => blue.saved === before + 2, 'the form');
    await stopWorker();
    world.proxy.release();
    await frame.locator('#form', { hasText: 'text=slow' }).waitFor();
    expect(blue.saved).toBe(before + 2);

    // With no connection and no worker there is still no other way out.
    world.proxy.down = true;
    world.proxy.cut();
    await stopWorker();
    const pending = frame.evaluate(() => fetch('/about?offline').then((r) => r.status));
    await wait(700);
    world.proxy.down = false;
    expect(await pending).toBe(200);
  }, 60_000);

  it('stops when the computer revokes the device, and pairs again', async () => {
    await select('Red');
    await shown(page, 'Red');
    await until(async () => (await status()) === 'connected', 'the connection');
    const [device] = await red.devices();
    expect(await red.revoke(device!.id)).toBe(true);
    await page.locator('#reason', { hasText: TEXTS.revoked }).waitFor();
    expect(await status()).toBe('revoked');
    expect(await page.locator('iframe:not([hidden])').count()).toBe(0);
    expect(await page.locator('#submit').textContent()).toBe(TEXTS.pairAgain);
    const connections = world.proxy.count('device');
    await wait(3_000);
    expect(world.proxy.count('device')).toBe(connections);
    // After a reload too: it is written down.
    await page.reload();
    await page.locator('#reason', { hasText: TEXTS.revoked }).waitFor();
    expect(world.proxy.count('device')).toBe(connections);
    await pairIn(page, await red.code());
    await shown(page, 'Red');
    expect(await status()).toBe('connected');
  }, 60_000);

  it('does not call an unknown refusal a revocation', async () => {
    await select('Blue');
    await shown(page, 'Blue');
    // The same computer comes back and does not know the device; it does not say why.
    await blue.stop();
    blue = await world.program('Blue', { keyFile: join(world.folder, 'blue.key') });
    await page.locator('#reason', { hasText: TEXTS.refused }).waitFor({ timeout: 20_000 });
    expect(await status()).toBe('refused');
    const connections = world.proxy.count('device');
    await until(() => world.proxy.count('device') > connections, 'one more try');
    await page.reload();
    await page.locator('#reason', { hasText: TEXTS.refused }).waitFor();
    await pairIn(page, await blue.code());
    await shown(page, 'Blue');
  }, 60_000);
});
