import test from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import ts from 'typescript';
const source = readFileSync(new URL('./profileCatalogHelpers.ts', import.meta.url), 'utf8');
const js = ts.transpileModule(source, { compilerOptions: { target: ts.ScriptTarget.ES2022, module: ts.ModuleKind.ESNext } }).outputText;
const api = await import(`data:text/javascript;base64,${Buffer.from(js).toString('base64')}`);
const jumpSource = readFileSync(new URL('./jumpProfiles.ts', import.meta.url), 'utf8');
const jumpJs = ts.transpileModule(jumpSource, { compilerOptions: { target: ts.ScriptTarget.ES2022, module: ts.ModuleKind.ESNext } }).outputText;
const jumpApi = await import(`data:text/javascript;base64,${Buffer.from(jumpJs).toString('base64')}`);
test('edited profile and literal jump references save correct credentials through full draft serializer', async () => {
  const target = api.profileToEditorDraft();
  target.name = 'target'; target.host = 'target'; target.user = 'target-user'; target.auth = api.authToDraft('Agent');
  const bastion = { id: 'jump-id', name: 'Bastion Profile', kind: 'ssh', ssh: { host: 'bastion', port: 2222, user: 'jump-user', auth: { PublicKey: { key_path: '/jump-key', passphrase: 'jump-pass' } }, jump_via: [] } };
  target.jumps = await api.resolveProfileEditorJumps('@jump-id\nraw@literal:2200', '', [], async () => jumpApi.parseJumpLines('@jump-id\nraw@literal:2200', api.authFromDraft(target.auth), [bastion]));
  const saved = api.profileFromEditorDraft(target, 'target-id');
  assert.deepEqual(saved.ssh.jump_via[0], bastion.ssh);
  assert.deepEqual(saved.ssh.jump_via[1], { host: 'literal', port: 2200, user: 'raw', auth: 'Agent', jump_via: [] });
  const reloaded = api.profileToEditorDraft(saved);
  assert.deepEqual(api.profileFromEditorDraft(reloaded, saved.id), saved);
  assert.throws(() => jumpApi.parseJumpLines('@missing', 'Agent', [bastion]), /not found/);
});
test('saving an unchanged profile preserves stable jump IDs without snapshot migration', () => {
  const original = { id: 'target-id', name: 'target', kind: 'ssh', ssh: { host: 'target', port: 22, user: 'u', auth: 'Agent', jump_via: [], jump_profile_ids: ['jump-id'] } };
  const saved = api.profileFromEditorDraft(api.profileToEditorDraft(original), original.id);
  assert.deepEqual(saved.ssh.jump_profile_ids, ['jump-id']);
  assert.deepEqual(saved.ssh.jump_via, []);
});
test('inheritance choices round trip without opting legacy hosts into group settings', () => {
  const original = { id: 'target', name: 'target', kind: 'ssh', group: 'prod/web', ssh: { host: 'h', port: 22, user: 'local', auth: 'Agent', jump_via: [], inherit: ['auth', 'proxy_id'] } };
  const draft = api.profileToEditorDraft(original);
  assert.deepEqual(draft.inherit, ['auth', 'proxy_id']);
  assert.deepEqual(api.profileFromEditorDraft(draft, original.id).ssh.inherit, ['auth', 'proxy_id']);
  const legacy = { ...original, ssh: { ...original.ssh, inherit: undefined } };
  assert.deepEqual(api.profileToEditorDraft(legacy).inherit, []);
  assert.deepEqual(api.profileToEditorDraft(undefined, 'prod').inherit, ['user', 'port', 'auth', 'proxy_id', 'jump']);
});
test('effective group preview applies ancestors by field and keeps explicit direct settings', () => {
  const profile = { id: 'target', name: 'target', kind: 'ssh', group: 'prod/web', ssh: { host: 'h', port: 22, user: 'local', auth: 'Agent', proxy_id: 'local-proxy', jump_via: [], inherit: ['user', 'proxy_id', 'jump'] } };
  const groups = { prod: { user: 'parent', port: 2222, proxy_id: 'proxy', jump_profile_ids: ['bastion'] }, 'prod/web': { user: 'child', proxy_id: null, jump_profile_ids: [] }, production: { user: 'wrong' } };
  const result = api.previewProfileInheritance(profile, groups);
  assert.equal(result.profile.ssh.user, 'child');
  assert.equal(result.profile.ssh.port, 22);
  assert.equal(result.profile.ssh.proxy_id, null);
  assert.deepEqual(result.profile.ssh.jump_profile_ids, []);
  assert.deepEqual(result.sources, { user: 'prod/web', proxy_id: 'prod/web', jump: 'prod/web' });
  assert.equal(profile.ssh.user, 'local');
});
test('preview leaves legacy host values independent and falls back when groups have no value', () => {
  const profile = { id: 'target', name: 'target', kind: 'ssh', group: 'prod', ssh: { host: 'h', port: 22, user: 'local', auth: 'Agent', jump_via: [] } };
  assert.equal(api.previewProfileInheritance(profile, { prod: { user: 'group' } }).profile.ssh.user, 'local');
  profile.ssh.inherit = ['user'];
  const fallback = api.previewProfileInheritance(profile, {});
  assert.equal(fallback.profile.ssh.user, 'local');
  assert.deepEqual(fallback.sources, {});
  assert.deepEqual(api.profileToEditorDraft().inherit, []);
});
test('group breadcrumbs retain each ancestor path', () => {
  assert.deepEqual(api.profileGroupBreadcrumbs(' prod / web / eu '), [
    { name: 'prod', path: 'prod' }, { name: 'web', path: 'prod/web' }, { name: 'eu', path: 'prod/web/eu' },
  ]);
  assert.deepEqual(api.profileGroupBreadcrumbs(null), []);
  assert.deepEqual(api.profileGroupBreadcrumbs('prod\\\\web>eu').map(crumb => crumb.path), ['prod', 'prod/web', 'prod/web/eu']);
});
test('full SSH, remote and nested jump drafts preserve original data on identity edits', () => {
  const auths = ['Agent', { Password: { secret: 'secret' } }, { PublicKey: { key_path: '/key', passphrase: 'pass' } }, { VaultRef: { entry_id: 'entry', passphrase_entry_id: 'pass-entry' } }];
  const hop = { host: 'jump', port: 2222, user: 'jump-user', auth: { PublicKey: { key_path: '/jump-key', passphrase: 'jump-pass' } }, jump_via: [{ host: 'outer', port: 22, user: 'outer-user', auth: 'Agent', jump_via: [] }] };
  const base = { schemaVersion: 7, id: 'id', name: 'name', group: 'prod/web', tags: ['one'], note: 'note', favorite: true, icon: { kind: 'remote', value: 'https://example/icon.svg' } };
  const cases = auths.map(auth => ({ ...base, kind: 'ssh', ssh: { host: 'host', port: 2222, user: 'user', auth, jump_via: [hop] } }));
  for (const kind of ['rdp', 'vnc']) cases.push({ ...base, kind, [kind]: { host: 'remote', port: kind === 'rdp' ? 3389 : 5901, ssh_profile_id: 'tunnel', local_bind_port: 4444 } });
  for (const original of cases) {
    const draft = api.profileToEditorDraft(original);
    draft.name = 'edited';
    const saved = api.profileFromEditorDraft(draft, original.id);
    assert.deepEqual(saved, { ...original, name: 'edited' });
    if (saved.kind === 'ssh') saved.ssh.jump_via[0].host = 'changed-copy';
    assert.equal(original.kind === 'ssh' ? original.ssh.jump_via[0].host : 'jump', 'jump');
  }
});
test('unchanged jump lines keep per-hop authentication and never require catalog access', async () => {
  const original = [{ host: 'bastion', port: 22, user: 'u', auth: { Password: { secret: 'per-hop' } }, jump_via: [] }];
  const next = await api.resolveProfileEditorJumps('u@bastion', 'u@bastion', original, async () => { throw Error('must not load'); });
  assert.deepEqual(next, original);
  next[0].auth.Password.secret = 'copy';
  assert.equal(original[0].auth.Password.secret, 'per-hop');
});
test('edited jump lines use resolved credentials and failures propagate without mutating saved chain', async () => {
  const original = [{ host: 'old', port: 22, user: 'u', auth: 'Agent', jump_via: [] }];
  const resolved = [{ host: 'new', port: 2222, user: 'n', auth: { VaultRef: { entry_id: 'vault' } }, jump_via: [] }];
  assert.deepEqual(await api.resolveProfileEditorJumps('n@new:2222', 'u@old', original, async () => resolved), resolved);
  await assert.rejects(api.resolveProfileEditorJumps('invalid', 'u@old', original, async () => { throw Error('invalid jump'); }), /invalid jump/);
  assert.equal(original[0].host, 'old');
});
test('remote drafts apply tunnel edits and keep protocol defaults without SSH auth leaking', () => {
  for (const kind of ['rdp', 'vnc']) {
    const draft = api.profileToEditorDraft({ id: 'id', name: 'remote', kind, [kind]: { host: 'h', port: 1234, ssh_profile_id: null } });
    draft.remoteSshProfileId = 'new-tunnel'; draft.localBindPort = 5555; draft.port = 0;
    const saved = api.profileFromEditorDraft(draft, 'id');
    assert.deepEqual(saved[kind], { host: 'h', port: kind === 'rdp' ? 3389 : 5900, ssh_profile_id: 'new-tunnel', local_bind_port: 5555 });
    assert.equal('ssh' in saved, false);
    draft.remoteSshProfileId = ''; draft.localBindPort = '';
    assert.equal(api.profileFromEditorDraft(draft, 'id')[kind].ssh_profile_id, null);
    const zeroDraft = api.profileToEditorDraft({ id: 'id', name: 'remote', kind, [kind]: { host: 'h', port: 1234, ssh_profile_id: null, local_bind_port: 0 } });
    assert.equal(zeroDraft.localBindPort, '');
    assert.equal(api.profileFromEditorDraft(zeroDraft, 'id')[kind].local_bind_port, undefined);
  }
});
test('new and duplicated drafts retain defaults and remote direct configuration', () => {
  const draft = api.profileToEditorDraft(undefined, 'prod');
  assert.equal(draft.group, 'prod');
  draft.name = 'remote'; draft.kind = 'vnc'; draft.host = 'localhost'; draft.port = 5900;
  const saved = api.profileFromEditorDraft(draft, 'new-id');
  assert.equal(saved.id, 'new-id');
  assert.deepEqual(saved.vnc, { host: 'localhost', port: 5900, ssh_profile_id: null, local_bind_port: undefined });

  const rdpDraft = api.profileToEditorDraft(undefined, 'win');
  rdpDraft.kind = 'rdp'; rdpDraft.host = '10.0.0.10'; rdpDraft.port = 3389;
  rdpDraft.remoteUsername = 'Admin'; rdpDraft.remoteDomain = 'CORP';
  rdpDraft.remoteAuthMode = 'vault'; rdpDraft.remoteVaultEntryId = 'v-1'; rdpDraft.remotePassword = 'ignored';
  rdpDraft.remoteIgnoreCert = true; rdpDraft.rdpAudio = false; rdpDraft.remoteScaleMode = 'fit'; rdpDraft.remotePreferExternal = true;
  const rdpSaved = api.profileFromEditorDraft(rdpDraft, 'rdp-1');
  assert.deepEqual(rdpSaved.rdp, {
    host: '10.0.0.10', port: 3389, ssh_profile_id: null, local_bind_port: undefined,
    username: 'Admin', domain: 'CORP', vault_entry_id: 'v-1',
    ignore_cert: true, rdp_audio: false, scale_mode: 'fit', prefer_external: true,
  });

  const vncPwDraft = api.profileToEditorDraft({
    id: 'vnc-1',
    name: 'VNC Direct',
    kind: 'vnc',
    vnc: { host: '192.168.1.65', port: 5901, password: 'vnc-secret' },
  });
  assert.equal(vncPwDraft.remoteAuthMode, 'password');
  assert.equal(vncPwDraft.remotePassword, 'vnc-secret');
  const vncPwSaved = api.profileFromEditorDraft(vncPwDraft, 'vnc-1');
  assert.equal(vncPwSaved.vnc.password, 'vnc-secret');
  assert.equal(vncPwSaved.vnc.vault_entry_id, undefined);
});
const profiles = [{ id: 'a', group: 'prod', favorite: true }, { id: 'b', group: 'prod/web' }, { id: 'c', group: 'production' }, { id: 'd', group: null }];
test('group scope includes descendants but not similarly prefixed paths', () => {
  assert.deepEqual(profiles.filter(p => api.profileInScope(p, 'prod', false)).map(p => p.id), ['a', 'b']);
  assert.deepEqual(profiles.filter(p => api.profileInScope(p, '', false)).map(p => p.id), ['d']);
  assert.equal(profiles.filter(p => api.profileInScope(p, null, false)).length, 4);
  assert.deepEqual(profiles.filter(p => api.profileInScope(p, null, true)).map(p => p.id), ['a']);
});
test('selection reconciliation removes hidden/deleted ids without changing input', () => {
  const selected = new Set(['a', 'b', 'gone']);
  assert.deepEqual([...api.reconcileCatalogSelection(selected, [profiles[0]])], ['a']);
  assert.equal(selected.size, 3);
});
test('directory browsing distinguishes All, root, direct children and empty folders', () => {
  assert.deepEqual(api.catalogDirectory(profiles, ['prod/empty/deep', 'vacant'], 'prod'), { profiles: [profiles[0]], folders: [{ name: 'empty', path: 'prod/empty' }, { name: 'web', path: 'prod/web' }] });
  assert.deepEqual(api.catalogDirectory(profiles, ['vacant'], '').profiles, [profiles[3]]);
  assert.equal(api.catalogDirectory(profiles, [], null).profiles.length, 4);
  assert.deepEqual(api.catalogDirectory(profiles, ['vacant'], 'vacant'), { profiles: [], folders: [] });
});

test('directory scope excludes unrelated tree groups and root includes only descendants of root', () => {
  assert.deepEqual(api.catalogGroupPaths(['prod', 'prod/web', 'vacant', 'other/empty'], 'prod', ''), ['prod', 'prod/web']);
  assert.deepEqual(api.catalogGroupPaths(['prod', 'vacant'], '', ''), ['prod', 'vacant']);
  assert.deepEqual(api.catalogGroupPaths(['prod', 'vacant'], null, 'vac'), ['vacant']);
  assert.deepEqual(api.catalogDirectory(profiles, ['vacant', 'prod/empty'], null, 'vac').folders, [{ name: 'vacant', path: 'vacant' }]);
  assert.deepEqual(api.catalogDirectory(profiles, ['prod/vacant', 'other/vacant'], 'prod', 'vac').folders, [{ name: 'vacant', path: 'prod/vacant' }]);
});

test('root and scoped tree match grid directory entries and retain expandable descendants', () => {
  const all = [{ id: 'root', name: 'Root', group: null }, { id: 'direct', name: 'Direct', group: 'prod' }, { id: 'nested', name: 'Nested', group: 'prod/web' }, { id: 'unrelated', name: 'Other', group: 'other' }];
  const groups = ['prod/empty/deep', 'vacant'];
  for (const scope of ['', 'prod', 'prod/web', 'vacant']) {
    const grid = api.catalogDirectory(all, groups, scope);
    const tree = api.buildCatalogTree(all, groups, scope);
    assert.deepEqual(tree.folders.map(f => f.path), grid.folders.map(f => f.path), scope);
    assert.deepEqual(tree.profiles.map(p => p.id), grid.profiles.map(p => p.id), scope);
  }
  const root = api.buildCatalogTree(all, groups, '');
  assert.deepEqual(root.profiles.map(p => p.id), ['root']);
  const prod = root.folders.find(f => f.path === 'prod');
  assert.deepEqual(prod.profiles.map(p => p.id), ['direct']);
  assert.equal(prod.folders.find(f => f.path === 'prod/web').profiles[0].id, 'nested');
  assert.equal(prod.folders.find(f => f.path === 'prod/empty').folders[0].path, 'prod/empty/deep');
  assert.deepEqual(api.buildCatalogTree(all, groups, 'vacant').folders, []);
});

test('unknown view preferences fall back safely', () => {
  assert.equal(api.normalizeResourceView('grid'), 'grid');
  assert.equal(api.normalizeResourceView('list'), 'list');
  assert.equal(api.normalizeResourceView('tree'), 'tree');
  assert.equal(api.normalizeResourceView({ view: 'list' }), 'grid');
});
test('all supported authentication modes round trip without losing secrets', () => {
  for (const auth of ['Agent', { Password: { secret: 'secret' } }, { PublicKey: { key_path: '/key', passphrase: 'pass' } }, { VaultRef: { entry_id: 'entry', passphrase_entry_id: 'pass-entry' } }]) {
    assert.deepEqual(api.authFromDraft(api.authToDraft(auth)), auth);
  }
});
