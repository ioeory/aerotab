import test from 'node:test';
import assert from 'node:assert/strict';
import {
  formatUnixMode,
  formatFileDate,
  formatOwner,
  sortFileEntries,
  filterFileEntries,
  parseChmodInput,
  validateEntryName,
  normalizeLocalInputPath,
  quotePosixPath,
  isArchiveFilename,
  isLikelyTextEditable,
  isScriptFilename,
  formatTransferTimestamp,
} from './sftpFormatting.ts';
import {
  normalizeMarqueeRect,
  applyMarqueeSelection,
} from './sftpSelection.ts';
import {
  DEFAULT_SFTP_INTERACTION_SETTINGS,
  normalizeSftpInteractionSettings,
} from './sftpInteractionConfig.ts';
import {
  normalizeLocalDragItems,
  normalizeRemoteDragItems,
} from './sftpLocal.ts';
import {
  PathHistory,
  loadPinnedPaths,
  isPathPinned,
  togglePinnedPath,
} from './sftpNavigation.ts';

test('formatUnixMode renders symbolic rwx and special bits', () => {
  assert.equal(formatUnixMode(0o755), 'rwxr-xr-x');
  assert.equal(formatUnixMode(0o644), 'rw-r--r--');
  assert.equal(formatUnixMode(0o4755), 'rwsr-xr-x');
  assert.equal(formatUnixMode(0o2755), 'rwxr-sr-x');
  assert.equal(formatUnixMode(0o1777), 'rwxrwxrwt');
  assert.equal(formatUnixMode(0o4644), 'rwSr--r--');
  assert.equal(formatUnixMode(0), '');
});

test('formatFileDate formats same-year vs past-year timestamps', () => {
  const nowMs = new Date(2026, 11, 5, 12, 0, 0).getTime();
  const sameYearSec = Math.floor(new Date(2026, 7, 3, 9, 5, 0).getTime() / 1000);
  const prevYearSec = Math.floor(new Date(2023, 11, 26, 10, 0, 0).getTime() / 1000);
  assert.equal(formatFileDate(sameYearSec, nowMs), '03 Aug 09:05');
  assert.equal(formatFileDate(prevYearSec, nowMs), '26 Dec 2023');
  assert.equal(formatFileDate(null, nowMs), '');
});

test('formatOwner combines owner name and uid gracefully', () => {
  assert.equal(formatOwner({ owner: 'devops', uid: 1001 }), 'devops [1001]');
  assert.equal(formatOwner({ owner: 'devops', uid: null }), 'devops');
  assert.equal(formatOwner({ owner: null, uid: 1001 }), '[1001]');
  assert.equal(formatOwner({ owner: null, uid: null }), '');
});

test('sortFileEntries keeps directories grouped first across all sort keys', () => {
  const rows = [
    { name: 'z.txt', kind: 'File', size: 10, mtime: 300, mode: 0o600, owner: 'bob', uid: 2 },
    { name: 'a.txt', kind: 'File', size: 200, mtime: 100, mode: 0o755, owner: 'alice', uid: 1 },
    { name: 'dirB', kind: 'Dir', size: 0, mtime: 50, mode: 0o755, owner: 'root', uid: 0 },
    { name: 'dirA', kind: 'Dir', size: 0, mtime: 400, mode: 0o700, owner: 'root', uid: 0 },
  ];
  const bySizeDesc = sortFileEntries(rows, { key: 'size', dir: 'desc' });
  assert.deepEqual(bySizeDesc.map((r) => r.name), ['dirA', 'dirB', 'a.txt', 'z.txt']);
  const byNameDesc = sortFileEntries(rows, { key: 'name', dir: 'desc' });
  assert.deepEqual(byNameDesc.map((r) => r.name), ['dirB', 'dirA', 'z.txt', 'a.txt']);
  const byMtimeAsc = sortFileEntries(rows, { key: 'mtime', dir: 'asc' });
  assert.deepEqual(byMtimeAsc.map((r) => r.name), ['dirB', 'dirA', 'a.txt', 'z.txt']);
  const byModeAsc = sortFileEntries(rows, { key: 'mode', dir: 'asc' });
  assert.deepEqual(byModeAsc.map((r) => r.name), ['dirA', 'dirB', 'z.txt', 'a.txt']);
  const byOwnerAsc = sortFileEntries(rows, { key: 'owner', dir: 'asc' });
  assert.deepEqual(byOwnerAsc.map((r) => r.name), ['dirA', 'dirB', 'a.txt', 'z.txt']);
  const localDirsFirst = sortFileEntries(
    [{ name: 'b.txt', kind: 'file', size: 1 }, { name: 'aDir', kind: 'dir', size: 0 }],
    { key: 'name', dir: 'asc' },
  );
  assert.deepEqual(localDirsFirst.map((r) => r.name), ['aDir', 'b.txt']);
});

test('filterFileEntries matches case-insensitively', () => {
  const rows = [{ name: 'nginx.conf' }, { name: 'README.md' }, { name: 'docker-compose.yml' }];
  assert.deepEqual(filterFileEntries(rows, '  CONF ').map((r) => r.name), ['nginx.conf']);
  assert.equal(filterFileEntries(rows, '').length, 3);
});

test('parseChmodInput validates octal and protects against zeroing mode on relative +x', () => {
  assert.equal(parseChmodInput('755'), 0o755);
  assert.equal(parseChmodInput('0644'), 0o644);
  assert.equal(parseChmodInput('u+x', 0o644), 0o744);
  assert.equal(parseChmodInput('a+x', 0o644), 0o755);
  assert.equal(parseChmodInput('u+x', 0), null);
  assert.equal(parseChmodInput('a+x'), null);
  assert.equal(parseChmodInput('999'), null);
  assert.equal(parseChmodInput('77777'), null);
});

test('validateEntryName rejects unsafe or reserved names', () => {
  assert.equal(validateEntryName(''), 'empty');
  assert.equal(validateEntryName('  '), 'empty');
  assert.equal(validateEntryName('.'), 'reserved');
  assert.equal(validateEntryName('..'), 'reserved');
  assert.equal(validateEntryName('a/b'), 'separator');
  assert.equal(validateEntryName('a\\b'), 'separator');
  assert.equal(validateEntryName('a\nb'), 'control');
  assert.equal(validateEntryName('valid-file_1.txt'), null);
});

test('normalizeLocalInputPath expands bare Windows drive letters', () => {
  assert.equal(normalizeLocalInputPath('C:'), 'C:\\');
  assert.equal(normalizeLocalInputPath(' d: '), 'd:\\');
  assert.equal(normalizeLocalInputPath('/var/log'), '/var/log');
});

test('quotePosixPath safely quotes shells and rejects control characters', () => {
  assert.equal(quotePosixPath('/home/my dir'), "'/home/my dir'");
  assert.equal(quotePosixPath("/tmp/it's/$(whoami)"), "'/tmp/it'\\''s/$(whoami)'");
  assert.equal(quotePosixPath('/tmp/bad\npath'), null);
  assert.equal(quotePosixPath('/tmp/bad\x03path'), null);
  assert.equal(quotePosixPath('/tmp/bad\x04path'), null);
  assert.equal(quotePosixPath('/tmp/bad\x1bpath'), null);
  assert.equal(quotePosixPath(''), null);
});

test('PathHistory handles back, forward, peek, branch truncation, recent dedupe, and cap', () => {
  const h = new PathHistory('/home');
  assert.equal(h.canBack(), false);
  assert.equal(h.peekBack(), null);
  h.push('/etc');
  h.push('/etc');
  h.push('/var/log');
  assert.equal(h.canBack(), true);
  assert.equal(h.peekBack(), '/etc');
  assert.equal(h.current(), '/var/log');
  assert.equal(h.back(), '/etc');
  assert.equal(h.canForward(), true);
  assert.equal(h.peekForward(), '/var/log');
  assert.equal(h.forward(), '/var/log');
  assert.equal(h.back(), '/etc');
  h.push('/opt');
  assert.equal(h.canForward(), false);
  assert.equal(h.peekForward(), null);
  assert.deepEqual(h.recent(), ['/opt', '/etc', '/home']);
  for (let i = 0; i < 60; i += 1) h.push(`/d/${i}`);
  assert.equal(h.recent(100).length, 50);
});

test('pinned path helpers persist, toggle, and cap per endpoint', () => {
  const prev = globalThis.localStorage;
  const store = new Map();
  globalThis.localStorage = {
    getItem: (k) => (store.has(k) ? store.get(k) : null),
    setItem: (k, v) => { store.set(k, String(v)); },
  };
  try {
    assert.deepEqual(loadPinnedPaths('host1'), []);
    assert.equal(isPathPinned('host1', '/etc'), false);
    togglePinnedPath('host1', '/etc');
    assert.equal(isPathPinned('host1', '/etc'), true);
    assert.deepEqual(loadPinnedPaths('host1'), ['/etc']);
    togglePinnedPath('host1', '/etc');
    assert.equal(isPathPinned('host1', '/etc'), false);
    for (let i = 0; i < 30; i += 1) togglePinnedPath('host1', `/p/${i}`);
    assert.equal(loadPinnedPaths('host1').length, 25);
  } finally {
    if (prev === undefined) delete globalThis.localStorage;
    else globalThis.localStorage = prev;
  }
});

test('file classification, transfer timestamp, and interaction defaults behave accurately', () => {
  assert.equal(isLikelyTextEditable('deploy.sh', 1024), true);
  assert.equal(isLikelyTextEditable('Dockerfile', 2048), true);
  assert.equal(isLikelyTextEditable('2026年學習程式：AI革命.mp4', 4096), false);
  assert.equal(isLikelyTextEditable('huge.log', 600 * 1024), false);

  assert.equal(isArchiveFilename('backup.tar.gz'), true);
  assert.equal(isArchiveFilename('dist.ZIP'), true);
  assert.equal(isArchiveFilename('notes.txt'), false);

  assert.equal(isScriptFilename('run.py', 0), true);
  assert.equal(isScriptFilename('binary', 0o755), true);
  assert.equal(isScriptFilename('video.mp4', 0o644), false);

  const now = new Date(2026, 11, 5, 14, 0, 0).getTime();
  const sameDay = new Date(2026, 11, 5, 5, 38, 12).getTime();
  const prevDay = new Date(2026, 11, 4, 23, 1, 2).getTime();
  assert.equal(formatTransferTimestamp(sameDay, now), '05:38:12');
  assert.equal(formatTransferTimestamp(prevDay, now), '12-04 23:01:02');
  assert.equal(formatTransferTimestamp(undefined, now), '');

  assert.deepEqual(DEFAULT_SFTP_INTERACTION_SETTINGS, {
    localDoubleClick: 'transfer',
    remoteDoubleClick: 'transfer',
    preferredEditor: 'auto',
    externalEditAutoSync: true,
  });
  assert.deepEqual(
    normalizeSftpInteractionSettings({ localDoubleClick: 'openDefault', remoteDoubleClick: 'bogus', externalEditAutoSync: false }),
    {
      localDoubleClick: 'openDefault',
      remoteDoubleClick: 'transfer',
      preferredEditor: 'auto',
      externalEditAutoSync: false,
    },
  );
});

test('marquee selection and multi-item drag normalization support multi-file workflows', () => {
  const box = normalizeMarqueeRect(120, 80, 20, 30);
  const rows = ['a.txt', 'b.txt', 'c.txt'];
  const rects = [
    { left: 0, top: 10, right: 200, bottom: 25 },
    { left: 0, top: 28, right: 200, bottom: 52 },
    { left: 0, top: 55, right: 200, bottom: 75 },
  ];
  assert.deepEqual([...applyMarqueeSelection(rows, rects, box, false, new Set(['a.txt']))], ['b.txt', 'c.txt']);
  assert.deepEqual([...applyMarqueeSelection(rows, rects, box, true, new Set(['a.txt']))], ['a.txt', 'b.txt', 'c.txt']);

  assert.equal(normalizeLocalDragItems({ path: 'D:\\a.txt', name: 'a.txt', kind: 'file', size: 10 }).length, 1);
  assert.equal(
    normalizeRemoteDragItems({
      path: '/a',
      name: 'a',
      kind: 'File',
      size: 10,
      items: [
        { path: '/a', name: 'a', kind: 'File', size: 10 },
        { path: '/b', name: 'b', kind: 'Dir', size: 0 },
      ],
    }).length,
    2,
  );
});
