// The checks that need the real programs, the built shell and Chromium:
//   npm run test:bridge -- [test/bridge-browser.test.ts]
// Builds what they need, then runs the given Vitest file, or all of them. Anything missing is a
// failure here; a plain `npm test` skips these checks instead.
import { spawnSync } from 'node:child_process';
import { existsSync } from 'node:fs';
import { resolve } from 'node:path';
import { chromium } from 'playwright-core';

const root = resolve(import.meta.dirname, '../..');
const ALL = ['interop', 'bridge-browser', 'bridge-privacy', 'bridge-docs'].map((n) => `test/${n}.test.ts`);

function run(command, args, env = {}) {
  console.log(`> ${command} ${args.join(' ')}`);
  const { status, error } = spawnSync(command, args, { cwd: root, stdio: 'inherit', env: { ...process.env, ...env } });
  if (error) throw new Error(`cannot start ${command}: ${error.message}`);
  if (status !== 0) process.exit(status ?? 1);
}

const asked = process.argv.slice(2).map((f) => f.replace(/^web\//, ''));
const files = asked.length > 0 ? asked : ALL;
for (const file of files) {
  if (!existsSync(resolve(root, 'web', file))) throw new Error(`no such test: web/${file}`);
}

if (files.some((f) => /bridge-(browser|privacy)/.test(f))) {
  try {
    await (await chromium.launch()).close();
  } catch (e) {
    console.error(`Chromium cannot start. Run: npx playwright-core install --with-deps chromium-headless-shell\n${e}`);
    process.exit(1);
  }
}
run('cargo', ['build', '--locked', '-p', 'blindrelay', '--example', 'echo', '--example', 'bridge', '--features', 'bridge,server']);
run('cargo', ['build', '--locked', '-p', 'blindrelay-server']);
run('npm', ['run', '--silent', 'build:bridge']);
// The tests find these in CARGO_TARGET_DIR when it is set (web/test/echo-path.ts).
run('npx', ['vitest', 'run', '--root', 'web', ...files], {
  BLINDRELAY_ECHO: 'target/debug/examples/echo',
  BLINDRELAY_BRIDGE: 'target/debug/examples/bridge',
  BLINDRELAY_SERVER: 'target/debug/blindrelay',
});
