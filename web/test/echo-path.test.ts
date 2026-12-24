import { resolve } from 'node:path';
import { describe, expect, it } from 'vitest';
import { echoPath, startEcho } from './echo-path.js';

const root = '/repo';
const echo = 'target/debug/examples/echo';

describe('the path of the echo binary', () => {
  it('keeps an absolute path', () => {
    expect(echoPath('/bin/echo', root, '/build')).toBe('/bin/echo');
    expect(echoPath('/repo/target/echo', root, '/build')).toBe('/repo/target/echo');
  });

  it('looks for target/ in CARGO_TARGET_DIR', () => {
    expect(echoPath(echo, root, '/build')).toBe('/build/debug/examples/echo');
  });

  it('takes a relative CARGO_TARGET_DIR from the repository root', () => {
    expect(echoPath(echo, root, 'out/cargo')).toBe('/repo/out/cargo/debug/examples/echo');
    expect(echoPath(echo, root, '../build')).toBe('/build/debug/examples/echo');
  });

  it('takes target/ from the repository root without CARGO_TARGET_DIR', () => {
    const before = process.env.CARGO_TARGET_DIR;
    delete process.env.CARGO_TARGET_DIR;
    try {
      expect(echoPath(echo, root)).toBe('/repo/target/debug/examples/echo');
      process.env.CARGO_TARGET_DIR = '/build';
      expect(echoPath(echo, root)).toBe('/build/debug/examples/echo');
    } finally {
      if (before === undefined) delete process.env.CARGO_TARGET_DIR;
      else process.env.CARGO_TARGET_DIR = before;
    }
    expect(echoPath(echo, root, '')).toBe('/repo/target/debug/examples/echo');
  });

  it('takes every other relative path from the repository root', () => {
    expect(echoPath('bin/echo', root, '/build')).toBe('/repo/bin/echo');
    expect(echoPath('targets/echo', root, '/build')).toBe('/repo/targets/echo');
  });
});

describe('the start of the echo binary', () => {
  it('fails at once and names the path of a missing binary', async () => {
    const missing = resolve(import.meta.dirname, 'no-such-binary');
    await expect(startEcho(missing)).rejects.toThrow(`cannot start ${missing}: Error: spawn ${missing} ENOENT`);
  });

  it('fails at once when the binary ends without a line', async () => {
    await expect(startEcho('/usr/bin/true')).rejects.toThrow('cannot start /usr/bin/true: it ended before its first line (0)');
  });
});
