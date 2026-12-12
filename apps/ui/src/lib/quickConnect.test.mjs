import test from 'node:test';
import assert from 'node:assert/strict';
import {
  parseQuickConnectAddress,
  looksLikeQuickAddress,
  formatQuickAddressLabel,
} from './quickConnect.ts';

test('parseQuickConnectAddress parses host, user, port, ssh://, ssh CLI, and IPv6', () => {
  assert.deepEqual(parseQuickConnectAddress('10.192.3.5'), {
    host: '10.192.3.5',
    port: 22,
    user: 'root',
    explicitUser: false,
    explicitPort: false,
  });

  assert.deepEqual(parseQuickConnectAddress('root@10.192.3.5:2222'), {
    host: '10.192.3.5',
    port: 2222,
    user: 'root',
    explicitUser: true,
    explicitPort: true,
  });

  assert.deepEqual(parseQuickConnectAddress('ssh://devops@example.com:2200'), {
    host: 'example.com',
    port: 2200,
    user: 'devops',
    explicitUser: true,
    explicitPort: true,
  });

  assert.deepEqual(parseQuickConnectAddress('ssh -p 2222 ubuntu@10.0.0.8'), {
    host: '10.0.0.8',
    port: 2222,
    user: 'ubuntu',
    explicitUser: true,
    explicitPort: true,
  });

  assert.deepEqual(parseQuickConnectAddress('ssh root@10.0.0.8 -p 2022'), {
    host: '10.0.0.8',
    port: 2022,
    user: 'root',
    explicitUser: true,
    explicitPort: true,
  });

  assert.deepEqual(parseQuickConnectAddress('root@[::1]:2222'), {
    host: '::1',
    port: 2222,
    user: 'root',
    explicitUser: true,
    explicitPort: true,
  });

  assert.deepEqual(parseQuickConnectAddress('[2001:db8::1]'), {
    host: '2001:db8::1',
    port: 22,
    user: 'root',
    explicitUser: false,
    explicitPort: false,
  });

  assert.deepEqual(parseQuickConnectAddress('localhost'), {
    host: 'localhost',
    port: 22,
    user: 'root',
    explicitUser: false,
    explicitPort: false,
  });
});

test('parseQuickConnectAddress rejects empty, malformed, or out-of-range ports', () => {
  for (const bad of ['', '   ', 'host:0', 'host:99999', 'host:abc', 'user@', '@host', 'a b', 'ssh -p bad host']) {
    assert.equal(parseQuickConnectAddress(bad), null, `expected null for ${JSON.stringify(bad)}`);
  }
});

test('looksLikeQuickAddress distinguishes explicit addresses from plain search terms', () => {
  assert.equal(looksLikeQuickAddress('192.168.1.1'), true);
  assert.equal(looksLikeQuickAddress('devops@10.0.0.2'), true);
  assert.equal(looksLikeQuickAddress('myhost:2222'), true);
  assert.equal(looksLikeQuickAddress('ssh 10.0.0.2'), true);
  assert.equal(looksLikeQuickAddress('localhost'), true);
  assert.equal(looksLikeQuickAddress('uat'), false);
  assert.equal(looksLikeQuickAddress('my-server'), false);
});

test('formatQuickAddressLabel preserves explicit user and non-default port', () => {
  assert.equal(formatQuickAddressLabel(parseQuickConnectAddress('10.0.0.1')), '10.0.0.1');
  assert.equal(formatQuickAddressLabel(parseQuickConnectAddress('devops@10.0.0.1:2222')), 'devops@10.0.0.1:2222');
  assert.equal(formatQuickAddressLabel(parseQuickConnectAddress('[::1]:2222')), '[::1]:2222');
});
