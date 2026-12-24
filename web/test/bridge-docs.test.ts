// The documents of the HTTP bridge say what the code does. The browser test runs the same steps.
import { execFileSync } from 'node:child_process';
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { describe, expect, it } from 'vitest';
import * as api from '../src/index.js';
import { HTTP_PATH } from '../src/bridge.js';
import { MAX_MESSAGE } from '../src/session.js';
import { TEXTS } from '../src/texts.js';
import { localSteps, root } from './bridge-fixture.js';

const file = (path: string) => readFileSync(join(root, path), 'utf8');
const readme = file('README.md');
const protocol = file('docs/protocol.md');
const rust = file('crates/blindrelay/src/bridge.rs');
/** The first block of this language after a heading. */
const block = (text: string, heading: string, language: string) => {
  const found = new RegExp(`${heading}\\n[\\s\\S]*?\`\`\`${language}\\n([\\s\\S]*?)\`\`\``).exec(text);
  if (!found) throw new Error(`no ${language} after ${heading}`);
  return found[1]!;
};
/** The strings of a Rust constant. */
const list = (name: string) => [...new RegExp(`const ${name}: &\\[&str\\] = &\\[([^\\]]*)\\]`).exec(rust)![1]!.matchAll(/"([^"]+)"/g)].map((m) => m[1]!);

describe('the README', () => {
  const scripts = (JSON.parse(file('package.json')) as { scripts: Record<string, string> }).scripts;

  it('has steps that exist', () => {
    const steps = localSteps();
    expect(steps.map((s) => s.slice(0, 2).join(' '))).toEqual(['npm ci', 'npm run', 'cargo run', 'cargo run']);
    expect(scripts[steps[1]![2]!]).toBe('node web/scripts/build-bridge.mjs');
    expect(scripts['test:bridge']).toBe('node web/scripts/test-bridge.mjs');
    const [server, example] = steps.slice(2) as [string[], string[]];
    const main = file('crates/blindrelay-server/src/main.rs');
    for (const option of server.slice(server.indexOf('--') + 1).filter((w) => w.startsWith('--'))) {
      expect(main).toContain(`${option.slice(2).replace(/-/g, '_')}:`);
    }
    const at = server[server.indexOf('--listen') + 1]!;
    expect(example).toContain(`ws://${at}`);
    expect(readme).toContain(`<http://${at}/>`);
    const features = example[example.indexOf('--features') + 1]!.split(',');
    const needed = /name = "bridge"\nrequired-features = \[([^\]]*)\]/.exec(file('crates/blindrelay/Cargo.toml'))![1]!;
    expect(features).toEqual([...needed.matchAll(/"(\w+)"/g)].map((m) => m[1]));
    const source = file('crates/blindrelay/examples/bridge.rs');
    for (const command of ['pair', 'devices', 'revoke']) expect(source).toContain(`("${command}", `);
    expect(source).toContain('"--name"');
  });

  it('has a config that builds', () => {
    const config = JSON.parse(block(readme, '### Your words and your prefix', 'json')) as { prefix: string; texts: object };
    for (const key of Object.keys(config.texts)) expect(TEXTS).toHaveProperty(key);
    const folder = mkdtempSync(join(tmpdir(), 'blindrelay-docs-'));
    const build = (given: object) => {
      const path = join(folder, 'bridge.json');
      writeFileSync(path, JSON.stringify(given));
      execFileSync(process.execPath, [join(root, 'web/scripts/build-bridge.mjs'), '--config', path, '--out', join(folder, 'out')], { stdio: 'pipe' });
      return readFileSync(join(folder, 'out/.blindrelay-sw.js'), 'utf8');
    };
    try {
      const worker = build(config);
      expect(JSON.parse(readFileSync(join(folder, 'out/.blindrelay/shell/config.json'), 'utf8'))).toEqual(config);
      // Other words make another worker, so a browser that has the shell takes them.
      expect(build({ ...config, prefix: 'other1' })).not.toBe(worker);
      expect(() => build({ texts: { titel: 'x' } })).toThrow('texts.titel');
    } finally {
      rmSync(folder, { recursive: true });
    }
  }, 30_000);

  it('serves two products by HTTPS with WebSockets', () => {
    const unit = block(readme, '## Your own relay', 'ini');
    const apps = [...unit.matchAll(/--app (\S+)=(\S+)/g)].map((m) => ({ host: m[1]!, folder: m[2]! }));
    expect(new Set(apps.map((a) => a.host)).size).toBe(2);
    expect(new Set(apps.map((a) => a.folder)).size).toBe(2);
    expect(unit).toContain('--behind-proxy');
    const caddy = block(readme, '## Your own relay', 'caddyfile');
    expect(caddy.split(' {')[0]!.split(', ')).toEqual(apps.map((a) => a.host));
    expect(caddy).toContain(`reverse_proxy ${/--listen (\S+)/.exec(unit)![1]}`);
    expect(readme).toContain('passes WebSockets');
    expect(readme).toContain('https://notes.example/');
  });

  it('warns about the shared storage and uses only names of examples', () => {
    expect(readme).toContain('All pages of one origin share one storage');
    expect(readme).toContain('pair only computers whose pages you trust');
    const hosts = [...`${readme}${protocol}`.matchAll(/\b(?:https?|wss?):\/\/([^/\s`)>"'…:]+)/g)].map((m) => m[1]!);
    const known = /(^|\.)example$|^127\.0\.0\.1$|^github\.com$/;
    expect(hosts.filter((h) => !known.test(h))).toEqual([]);
  });
});

describe('the protocol', () => {
  const part = protocol.slice(protocol.indexOf('## HTTP requests'));

  it('has the path, the shapes and the limit of the code', () => {
    expect(part).toContain(`\`${HTTP_PATH}\``);
    expect(file('crates/blindrelay/src/lib.rs')).toContain(`HTTP_PATH: &str = "${HTTP_PATH}"`);
    expect(part).toContain(`${MAX_MESSAGE} bytes`);
    const [request, response] = [...part.matchAll(/```json\n([\s\S]*?)```/g)].map((m) => JSON.parse(m[1]!) as object);
    const fields = (name: string) => [...new RegExp(`pub struct ${name} \\{([\\s\\S]*?)\\n\\}`).exec(rust)![1]!.matchAll(/pub (\w+):/g)].map((m) => m[1]);
    expect(Object.keys(request!)).toEqual(fields('HttpRequest'));
    expect(Object.keys(response!)).toEqual(fields('HttpResponse'));
  });

  it('names every refused header and every rule', () => {
    const headers = part.slice(part.indexOf('### Headers'), part.indexOf('### Errors'));
    const named = [...headers.matchAll(/`([a-z-]+)`/g)].map((m) => m[1]!);
    expect(named.sort()).toEqual([...list('CONNECTION'), ...list('SPOOFED'), ...list('SPOOFED_PREFIXES'), 'content-length', 'set-cookie'].sort());
    const code = rust.split('#[cfg(test)]')[0]!;
    const rules = new Set([...code.matchAll(/"(bridge\.[a-z_]+)"/g)].map((m) => m[1]!));
    for (const rule of rules) expect(part).toContain(`\`${rule}\``);
    for (const m of part.matchAll(/`(bridge\.[a-z_]+)`/g)) expect(rules).toContain(m[1]);
  });

  it('has the rules for redirects and for a second try', () => {
    for (const text of ['### Redirects', 'at most 20 in a row', '### After a break', 'may have been handled', 'the only sign of a revocation']) {
      expect(part).toContain(text);
    }
  });
});

it('the changelog has every new or changed public name', () => {
  const changelog = file('CHANGELOG.md');
  // The functions of the private module are not public names.
  const top = rust.split('#[cfg(test)]')[0]!.replace(/^mod bytes \{[\s\S]*?^\}/m, '');
  const names = [...top.matchAll(/^ *pub (?:fn|struct|trait|const) (\w+)/gm)].map((m) => m[1]!);
  names.push('Bridge::new', 'Bridge::with_api', 'HttpHandler::request');
  names.push('MAX_MESSAGE', 'HTTP_PATH', 'Error::TooLarge', 'Session::seal', 'DeviceSession::request_with_timeout');
  names.push('DeviceSession.keepAlive', 'DeviceSession.refused', 'DeviceSession.request', 'HttpRequest', 'HttpResponse');
  const from = /export \{([^}]*)\} from '\.\/bridge\.js'/.exec(file('web/src/index.ts'))![1]!;
  const exported = [...from.matchAll(/(?:type )?(\w+)/g)].map((m) => m[1]!).filter((n) => n !== 'type');
  for (const name of ['httpRequest', 'followRedirects', 'localRedirect', 'BridgeError']) expect(api).toHaveProperty(name);
  for (const name of [...names, ...exported]) expect(changelog, name).toMatch(new RegExp(`\`(?:[\\w:.]*[:.])?${name.replace(/[.]/g, '\\.')}\``));
});
