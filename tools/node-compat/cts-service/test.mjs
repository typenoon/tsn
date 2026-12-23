// From the repo root, run TSN=$PWD/target/release/tsn node tools/node-compat/cts-service/test.mjs
import assert from 'node:assert/strict';
import { spawn, spawnSync } from 'node:child_process';
import { once } from 'node:events';
import { copyFileSync, mkdirSync, mkdtempSync, rmSync } from 'node:fs';
import { join, resolve } from 'node:path';
import { createInterface } from 'node:readline';

const cases = [
  ['/catalog/tea?lang=zh', 200, { name: '青茶', display: 'CNY 35' }],
  ['/catalog/plate', 200, { name: '碟', display: 'CNY 12' }],
  ['/catalog/other', 404, { error: 'missing' }],
];

async function check(command, args, cwd) {
  const child = spawn(command, args, { cwd, stdio: ['ignore', 'inherit', 'pipe'] });
  const done = once(child, 'close');
  const timeout = setTimeout(() => child.kill('SIGKILL'), 15000);
  try {
    const lines = createInterface({ input: child.stderr });
    const [ready] = await Promise.race([once(lines, 'line'), done]);
    assert.match(ready, /^READY [1-9]\d*$/);
    for (const [path, status, body] of cases) {
      const response = await fetch('http://127.0.0.1:' + ready.slice(6) + path, {
        headers: { connection: 'close' }, signal: AbortSignal.timeout(5000),
      });
      assert.equal(response.status, status);
      assert.equal(response.headers.get('content-type'), 'application/json; charset=utf-8');
      assert.equal(response.headers.get('x-currency'), 'CNY');
      assert.equal(await response.text(), JSON.stringify(body));
    }
    assert.deepEqual(await done, [0, null]);
  } finally {
    clearTimeout(timeout);
    if (child.exitCode === null && child.signalCode === null) child.kill('SIGKILL');
    await done;
  }
}

const dir = mkdtempSync(resolve('.cts-service-'));
try {
  const src = join(dir, 'src');
  const entry = join(src, 'main.cts');
  const app = join(dir, 'app');
  const cwd = join(dir, 'empty');
  mkdirSync(src);
  for (const file of ['main.cts', 'config.json']) {
    copyFileSync(join(import.meta.dirname, file), join(src, file));
  }
  const tsn = process.env.TSN || resolve('target/release/tsn');
  const build = spawnSync(tsn, ['build', ...process.argv.slice(2), entry, '-o', app], {
    stdio: 'inherit', timeout: 180000, env: { ...process.env, TSN_LIB: resolve('lib') },
  });
  if (build.error) throw build.error;
  assert.equal(build.status, 0);
  await check(process.execPath, [entry], src);
  rmSync(src, { recursive: true });
  mkdirSync(cwd);
  await check(app, [], cwd);
  console.log('PASS .cts HTTP catalog (Node and native)');
} finally {
  rmSync(dir, { recursive: true, force: true });
}
