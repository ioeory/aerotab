import test from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import ts from 'typescript';
async function load(name) {
  let source = '';
  try { source = readFileSync(new URL(`./${name}.ts`, import.meta.url), 'utf8'); } catch {}
  const js = ts.transpileModule(source, { compilerOptions: { target: ts.ScriptTarget.ES2022, module: ts.ModuleKind.ESNext } }).outputText;
  return import(`data:text/javascript;base64,${Buffer.from(js).toString('base64')}`);
}
const connections = await load('sftpConnections');
const workspace = await load('fileWorkspace');
const queue = await load('transferQueue');
const tick = () => new Promise(resolve => setImmediate(resolve));
test('browser release does not close a session retained by a queued task', async () => {
  const closed = [];
  const manager = new connections.SftpConnections(async () => 'session', async id => closed.push(id));
  const browser = manager.acquire('profile', {});
  assert.equal(await browser.ready, 'session');
  const task = manager.retainSession('session');
  browser.release();
  assert.deepEqual(closed, []);
  task.release(); await tick();
  assert.deepEqual(closed, ['session']);
});
test('late connections are reclaimed after browser closes and cannot be retained', async () => {
  let resolve; const closed = [];
  const manager = new connections.SftpConnections(() => new Promise(r => { resolve = r; }), async id => closed.push(id));
  const lease = manager.acquire('p', {});
  lease.release(); resolve('late');
  await assert.rejects(lease.ready, /released/); await tick();
  assert.deepEqual(closed, ['late']);
  assert.throws(() => manager.retainSession('late'), /unavailable/);
});
test('each side permits independent same-host tabs and serializes no runtime secrets', () => {
  const model = new workspace.FileWorkspace();
  const a = model.add('left', 'p', '/one'); const b = model.add('left', 'p', '/two');
  model.add('right', 'p', '/three');
  model.activate('left', a.id); model.close('left', b.id);
  assert.equal(model.active('left').path, '/one');
  a.sessionId = 'DO_NOT_SAVE'; a.credentials = 'DO_NOT_SAVE';
  const raw = JSON.stringify(model.serialize()); assert.ok(!raw.includes('DO_NOT_SAVE'));
  const restored = new workspace.FileWorkspace(model.serialize());
  assert.equal(restored.active('right').path, '/three');
});
test('queue holds leases while queued and cancel waits for executor settlement before retry', async () => {
  let finish; let releases = 0;
  const q = new queue.TransferQueue(async (_task, context) => { await new Promise(r => { finish = r; }); context.checkCanceled(); }, () => ({ release() { releases++; } }));
  const id = q.enqueue({ name: 'f', source: { kind: 'remote', sessionId: 's', path: '/f' }, destination: { kind: 'local', path: '/f' }, entryKind: 'File', size: 4 });
  await tick(); q.cancel(id);
  assert.equal(q.tasks[0].status, 'canceling'); assert.equal(q.retry(id), false); assert.equal(releases, 0);
  finish(); await q.idle();
  assert.equal(q.tasks[0].status, 'canceled'); assert.equal(releases, 1);
  assert.ok(!JSON.stringify(q.serialize()).includes('sessionId'));
});
test('chunk copier accepts short reads, uses actual offsets and rejects premature EOF', async () => {
  const writes = []; let progress = 0;
  const result = await queue.copyChunks(5, async (offset) => new Uint8Array(offset === 0 ? 2 : 3), async (offset, bytes) => writes.push([offset, bytes.length]), value => { progress = value; });
  assert.equal(result, 5); assert.equal(progress, 5); assert.deepEqual(writes, [[0, 2], [2, 3]]);
  await assert.rejects(queue.copyChunks(5, async () => new Uint8Array(), async () => {}, () => {}), /EOF/);
  await queue.copyChunks(0, async () => { throw Error('must not read'); }, async (offset, bytes) => writes.push([offset, bytes.length]), () => {});
  assert.deepEqual(writes.at(-1), [0, 0]);
});
test('chunk copier preserves offsets beyond four GiB without bitwise coercion', async () => {
  const total = 2 ** 32 + 5; const offsets = [];
  await queue.copyChunks(total, async (offset, len) => { offsets.push(offset); return { byteLength: len }; }, async () => {}, () => {}, () => {}, 2 ** 31);
  assert.deepEqual(offsets, [0, 2 ** 31, 2 ** 32]);
});
test('chunk copier resumes from a breakpoint offset', async () => {
  const writes = []; const progress = [];
  const result = await queue.copyChunks(
    10,
    async (offset, len) => new Uint8Array(len),
    async (offset, bytes) => writes.push([offset, bytes.length]),
    value => progress.push(value),
    () => {},
    4,
    6,
  );
  assert.equal(result, 10);
  assert.deepEqual(writes, [[6, 4]]);
  assert.deepEqual(progress, [6, 10]);
  assert.equal(queue.resumeOffsetForDestination(6, 10), 'resume');
  assert.equal(queue.resumeOffsetForDestination(10, 10), 'skip-complete');
  assert.equal(queue.resumeOffsetForDestination(12, 10), 'conflict');
});

test('queue supports pause/resume while keeping leases, and in-place retry with stale-session profileId fallback', async () => {
  let finish = () => {};
  let execCount = 0;
  let releases = 0;
  let activeSession = 's-old';
  let cancelCalls = 0;
  const q = new queue.TransferQueue(
    async (task, context) => {
      execCount += 1;
      if (execCount === 1) {
        await new Promise((r) => { finish = r; });
        context.checkCanceled();
      }
      if (execCount === 2) {
        throw new Error('transient failure');
      }
      assert.equal(task.source.sessionId, undefined);
      assert.equal(task.source.profileId, 'prof-1');
    },
    (id) => {
      if (id !== activeSession) throw new Error('session closed');
      return { release() { releases++; } };
    },
    async () => { cancelCalls += 1; },
  );

  const id1 = q.enqueue({
    name: 'big.iso',
    source: { kind: 'remote', sessionId: 's-old', profileId: 'prof-1', path: '/big.iso' },
    destination: { kind: 'local', path: '/tmp/big.iso' },
    entryKind: 'File',
    size: 100,
  });
  const id2 = q.enqueue({
    name: 'queued.txt',
    source: { kind: 'remote', sessionId: 's-old', profileId: 'prof-1', path: '/queued.txt' },
    destination: { kind: 'local', path: '/tmp/queued.txt' },
    entryKind: 'File',
    size: 10,
  });

  // execute() starts synchronously on the first task up to its first await.
  assert.equal(execCount, 1);
  assert.equal(q.tasks[0].status, 'running');
  q.pause(id2);
  assert.equal(q.tasks[1].status, 'paused');
  q.pause(id1);
  assert.equal(q.tasks[0].status, 'pausing');
  assert.equal(cancelCalls, 1);
  assert.equal(releases, 0);

  finish();
  await q.idle();
  assert.equal(q.tasks[0].status, 'paused');
  assert.equal(releases, 0); // leases retained while paused

  // Resume id1 -> resumes same attempt and fails on exec 2, releasing lease.
  q.resume(id1);
  await q.idle();
  assert.equal(q.tasks[0].status, 'error');
  assert.equal(q.tasks[0].attempts, 1);
  assert.equal(releases, 1);

  // Old session closes; retry in-place clears stale sessionId, increments attempts, and succeeds via profileId.
  activeSession = 's-new';
  assert.equal(q.retry(id1), true);
  await q.idle();
  assert.equal(q.tasks[0].status, 'done');
  assert.equal(q.tasks[0].attempts, 2);
  assert.equal(typeof q.tasks[0].createdAt, 'number');
  assert.equal(typeof q.tasks[0].startedAt, 'number');
  assert.equal(typeof q.tasks[0].finishedAt, 'number');

  const snapshot = q.serialize();
  const restored = new queue.TransferQueue(async () => {}, () => ({ release() {} }));
  restored.restore(snapshot);
  assert.equal(restored.tasks[0].finishedAt, q.tasks[0].finishedAt);

  // Delete paused queued task directly.
  q.remove([id2]);
  assert.equal(q.tasks.length, 1);
  assert.equal(releases, 2);
});
