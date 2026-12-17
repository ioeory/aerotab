import test from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import ts from 'typescript';

const source = readFileSync(new URL('./sftpLocal.ts', import.meta.url), 'utf8');
const transpiled = ts.transpileModule(source, {
  compilerOptions: { target: ts.ScriptTarget.ES2022, module: ts.ModuleKind.ESNext },
}).outputText;
const mod = await import(`data:text/javascript;base64,${Buffer.from(transpiled).toString('base64')}`);

const { DRIVES_ROOT, joinLocalPath, parentLocalPath } = mod;

test('parentLocalPath preserves leading slash on Unix absolute paths', () => {
  assert.equal(parentLocalPath('/home/ioe/Downloads/test.txt'), '/home/ioe/Downloads');
  assert.equal(parentLocalPath('/home/ioe/Downloads/'), '/home/ioe');
  assert.equal(parentLocalPath('/home/ioe'), '/home');
  assert.equal(parentLocalPath('/home'), '/');
  assert.equal(parentLocalPath('/'), '/');
});

test('parentLocalPath handles Windows drive and UNC paths', () => {
  assert.equal(parentLocalPath('C:\\Users\\ioe\\Downloads\\test.txt'), 'C:\\Users\\ioe\\Downloads');
  assert.equal(parentLocalPath('C:\\Users\\test.txt'), 'C:\\Users');
  assert.equal(parentLocalPath('C:\\test.txt'), 'C:\\');
  assert.equal(parentLocalPath('C:\\'), DRIVES_ROOT);
  assert.equal(parentLocalPath(DRIVES_ROOT), DRIVES_ROOT);
  assert.equal(parentLocalPath('\\\\server\\share\\dir\\test.txt'), '\\\\server\\share\\dir');
  assert.equal(parentLocalPath('\\\\server\\share\\test.txt'), '\\\\server\\share');
  assert.equal(parentLocalPath('\\\\server\\share'), '\\\\server\\share');
});

test('joinLocalPath preserves Unix root and Windows drive separators', () => {
  assert.equal(joinLocalPath('/', 'test.txt'), '/test.txt');
  assert.equal(joinLocalPath('/home/ioe', 'test.txt'), '/home/ioe/test.txt');
  assert.equal(joinLocalPath('/home/ioe/', 'test.txt'), '/home/ioe/test.txt');
  assert.equal(joinLocalPath('C:\\', 'test.txt'), 'C:\\test.txt');
  assert.equal(joinLocalPath('C:', 'test.txt'), 'C:\\test.txt');
  assert.equal(joinLocalPath('C:\\Users\\ioe', 'test.txt'), 'C:\\Users\\ioe\\test.txt');
  assert.equal(joinLocalPath(DRIVES_ROOT, 'C:\\'), 'C:\\');
});
