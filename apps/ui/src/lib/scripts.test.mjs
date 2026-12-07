import test from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import ts from 'typescript';
const source = readFileSync(new URL('./scripts.ts', import.meta.url), 'utf8');
const js = ts.transpileModule(source, { compilerOptions: { target: ts.ScriptTarget.ES2022, module: ts.ModuleKind.ESNext } }).outputText;
const api = await import(`data:text/javascript;base64,${Buffer.from(js).toString('base64')}`);

test('draft metadata contains only script fields and normalizes multi-host profile_ids', () => {
  assert.deepEqual(
    api.scriptPayload({
      id: 's',
      name: ' N ',
      command: 'echo ok',
      description: 'd',
      profile_id: 'p',
      ssh: { auth: { Password: { secret: 'hidden' } } },
      version: 2,
    }),
    {
      id: 's',
      name: 'N',
      command: 'echo ok',
      description: 'd',
      profile_id: 'p',
      profile_ids: ['p'],
      use_sudo: false,
      params: [],
      default_args: '',
    },
  );
  assert.deepEqual(
    api.scriptPayload({
      id: 's2',
      name: 'Multi',
      command: 'echo {{svc}}',
      description: '',
      profile_id: null,
      profile_ids: ['p1', 'p2', 'p1'],
      use_sudo: true,
      params: [{ name: ' svc ', label: ' Service ', default_value: 'nginx', required: true }],
      default_args: '-c 5',
    }),
    {
      id: 's2',
      name: 'Multi',
      command: 'echo {{svc}}',
      description: '',
      profile_id: 'p1',
      profile_ids: ['p1', 'p2'],
      use_sudo: true,
      params: [{ name: 'svc', label: 'Service', default_value: 'nginx', required: true }],
      default_args: '-c 5',
    },
  );
});

test('extractCommandPlaceholders finds unique variable placeholders', () => {
  assert.deepEqual(
    api.extractCommandPlaceholders('systemctl restart {{svc}} && echo {{env}} {{svc}} {{bad-name}}'),
    ['svc', 'env'],
  );
});

test('run requires a prepared explicit confirmation and never uses terminal write', async () => {
  const calls = [];
  const rpc = {
    call: async (method, params) => {
      calls.push([method, params]);
      return method === 'scripts.prepare'
        ? { token: 't', profile_id: 'p', target: 'root@host:22', script_name: 'N', command: 'echo ok' }
        : { id: 'task' };
    },
  };
  const runner = new api.ScriptRunner(rpc);
  await assert.rejects(runner.confirm(), /confirmation/);
  assert.deepEqual(calls, []);
  await runner.prepare('s', 'p');
  assert.equal(calls.length, 1);
  await runner.confirm();
  assert.deepEqual(calls.map(x => x[0]), ['scripts.prepare', 'scripts.run']);
  assert.deepEqual(calls[1][1], { token: 't' });
  await assert.rejects(runner.confirm(), /confirmation/);
});

test('multi-host prepare passes profile_ids, params, args, and sudo', async () => {
  const calls = [];
  const rpc = {
    call: async (method, params) => {
      calls.push([method, params]);
      if (method === 'scripts.prepare') {
        return {
          token: 'tok',
          profile_id: 'p1',
          target: 'u@h1:22 (+1)',
          targets: [{ profile_id: 'p1', target: 'u@h1:22' }, { profile_id: 'p2', target: 'u@h2:22' }],
          script_name: 'N',
          command: 'echo ok',
          timeout_seconds: 3600,
          output_limit: 262144,
          multi: true,
        };
      }
      return {
        batch_id: 'b1',
        tasks: [
          { id: 't1', status: 'queued', target: 'u@h1:22' },
          { id: 't2', status: 'queued', target: 'u@h2:22' },
        ],
      };
    },
  };
  const runner = new api.ScriptRunner(rpc);
  await runner.prepare('s', ['p1', 'p2'], 3600, {
    use_sudo: true,
    param_values: { svc: 'nginx' },
    args: '-c 5',
  });
  assert.deepEqual(calls[0], [
    'scripts.prepare',
    {
      id: 's',
      profile_ids: ['p1', 'p2'],
      timeout_seconds: 3600,
      use_sudo: true,
      param_values: { svc: 'nginx' },
      args: '-c 5',
    },
  ]);
  const created = await runner.confirm('secret');
  assert.equal(created.length, 2);
  assert.deepEqual(calls[1][1], { token: 'tok', sudo_password: 'secret' });
});

test('late status response cannot restore cancelled task', async () => {
  let release;
  const runner = new api.ScriptRunner({
    call: async (method) => (method === 'scripts.status' ? await new Promise(resolve => { release = resolve; }) : { id: 'task', status: 'cancelled' }),
  });
  runner.task = { id: 'task', status: 'running' };
  const pending = runner.refresh();
  await runner.cancel();
  release({ id: 'task', status: 'running' });
  await pending;
  assert.equal(runner.task.status, 'cancelled');
});

test('dismissing confirmation cannot run and failed cancel retains task', async () => {
  const runner = new api.ScriptRunner({
    call: async (method) => {
      if (method === 'scripts.cancel') throw Error('offline');
      return { token: 't' };
    },
  });
  await runner.prepare('s', 'p');
  runner.dismiss();
  await assert.rejects(runner.confirm());
  runner.task = { id: 'task', status: 'running' };
  await assert.rejects(runner.cancel());
  assert.equal(runner.task.status, 'running');
});
