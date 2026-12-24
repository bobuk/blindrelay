// Builds the shell of the HTTP bridge: a folder of static files for `blindrelay --app`.
//   npm run build:bridge -- [--config bridge.json] [--out dist/bridge]
// The config is JSON: `prefix`, the prefix of the product's pairing codes, and `texts`, any of the
// words of web/src/texts.ts. A new config gives the service worker a new version, so browsers that
// have the shell already take it.
import { createHash } from 'node:crypto';
import { mkdir, readFile, rename, writeFile } from 'node:fs/promises';
import { resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { parseArgs } from 'node:util';
import { rolldown } from 'rolldown';

const root = resolve(import.meta.dirname, '../..');

async function bundle(name, define = {}) {
  const build = await rolldown({
    input: resolve(root, 'web/src', name), platform: 'browser', transform: { define, target: 'es2022' },
  });
  const { output } = await build.generate({ format: 'iife', minify: true });
  await build.close();
  return output[0].code;
}

/** Checks a config: a word with a mistake in its name would be lost without a sound. */
async function readConfig(path) {
  const given = path ? JSON.parse(await readFile(path, 'utf8')) : {};
  const { prefix = 'bridge1', texts = {}, ...rest } = given;
  const source = await readFile(resolve(root, 'web/src/texts.ts'), 'utf8');
  const known = [...source.split('};')[0].matchAll(/^ {2}(\w+): '/gm)].map((m) => m[1]);
  const wrong = [
    ...Object.keys(rest),
    ...Object.entries(texts).filter(([k, v]) => !known.includes(k) || typeof v !== 'string').map(([k]) => `texts.${k}`),
  ];
  if (wrong.length > 0) throw new Error(`the config has something unknown: ${wrong.join(', ')}`);
  if (!/^[A-Za-z0-9-]+$/.test(prefix)) throw new Error('the prefix must be letters, digits and -');
  return { prefix, texts };
}

export async function buildBridge({ config, out = 'dist/bridge' } = {}) {
  const folder = resolve(root, out);
  const settings = JSON.stringify(await readConfig(config && resolve(config)));
  const [index, style, shell, draft] = await Promise.all([
    readFile(resolve(root, 'web/shell/index.html'), 'utf8'),
    readFile(resolve(root, 'web/shell/style.css'), 'utf8'),
    bundle('shell.ts'),
    bundle('service-worker.ts', { __VERSION__: '""' }),
  ]);
  const version = createHash('sha256').update([index, style, shell, draft, settings].join('\0')).digest('hex').slice(0, 16);
  const worker = await bundle('service-worker.ts', { __VERSION__: JSON.stringify(version) });
  await mkdir(resolve(folder, '.blindrelay/shell'), { recursive: true });
  // Each file is replaced whole, so two builds at once, or a server that reads, never see a part.
  const put = async (name, text) => {
    const path = resolve(folder, name);
    const draft = `${path}.${process.pid}.tmp`;
    await writeFile(draft, text);
    await rename(draft, path);
  };
  await Promise.all([
    put('index.html', index),
    put('.blindrelay/index.html', index),
    put('.blindrelay/shell/style.css', style),
    put('.blindrelay/shell/shell.js', shell),
    put('.blindrelay/shell/config.json', settings),
    put('.blindrelay-sw.js', worker),
  ]);
  return folder;
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  const { values } = parseArgs({ options: { config: { type: 'string' }, out: { type: 'string' } } });
  console.log(`the shell is in ${await buildBridge(values)}`);
}
