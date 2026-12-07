import fs from 'node:fs';
import path from 'node:path';
import { describe, expect, it } from 'vitest';

const REPO_ROOT = path.resolve(__dirname, '../..');
const RUST_RPC_PATH = path.join(REPO_ROOT, 'src-tauri/src/controller/rpc.rs');
const TS_CONTRACT_PATH = path.join(REPO_ROOT, 'src/lib/rpcContract.ts');
const SRC_ROOT = path.join(REPO_ROOT, 'src');

function extractRustDispatchCommands(rustSource: string): string[] {
  const matchIdx = rustSource.indexOf('match cmd {');
  expect(matchIdx).toBeGreaterThan(-1);
  const body = rustSource.slice(matchIdx);
  const commands: string[] = [];
  for (const line of body.split(/\r?\n/)) {
    const match = line.match(/^ {12}"([a-z0-9_]+)" =>/);
    if (match) {
      commands.push(match[1]);
    }
  }
  return commands;
}

function extractTsContractCommands(tsSource: string): string[] {
  const ifaceStart = tsSource.indexOf('export interface RpcContract {');
  expect(ifaceStart).toBeGreaterThan(-1);
  const afterStart = tsSource.slice(ifaceStart);
  const ifaceEnd = afterStart.indexOf('\n}');
  expect(ifaceEnd).toBeGreaterThan(0);
  const block = afterStart.slice(0, ifaceEnd);

  const commands: string[] = [];
  for (const line of block.split(/\r?\n/)) {
    const match = line.match(/^ {2}([a-z0-9_]+): \{/);
    if (match) {
      commands.push(match[1]);
    }
  }
  return commands;
}

function collectSourceFiles(dir: string): string[] {
  const files: string[] = [];
  for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
    const full = path.join(dir, entry.name);
    if (entry.isDirectory()) {
      if (entry.name === '__tests__') continue;
      files.push(...collectSourceFiles(full));
    } else if (/\.(ts|tsx)$/.test(entry.name) && entry.name !== 'rpcContract.ts') {
      files.push(full);
    }
  }
  return files;
}

describe('Typed RPC contract parity with Rust dispatch_rpc', () => {
  it('declares every Rust dispatch_rpc command with zero missing or extra keys', () => {
    const rustSource = fs.readFileSync(RUST_RPC_PATH, 'utf8');
    const tsSource = fs.readFileSync(TS_CONTRACT_PATH, 'utf8');

    const rustCmds = new Set(extractRustDispatchCommands(rustSource));
    const tsCmds = new Set(extractTsContractCommands(tsSource));

    expect(rustCmds.size).toBeGreaterThan(80);
    const missingInTs = [...rustCmds].filter((c) => !tsCmds.has(c)).sort();
    const extraInTs = [...tsCmds].filter((c) => !rustCmds.has(c)).sort();

    expect(missingInTs).toEqual([]);
    expect(extraInTs).toEqual([]);
  });

  it('has every frontend callRpc invocation typed against RpcContract without legacy generic overrides', () => {
    const tsSource = fs.readFileSync(TS_CONTRACT_PATH, 'utf8');
    const tsCmds = new Set(extractTsContractCommands(tsSource));
    const files = collectSourceFiles(SRC_ROOT);

    const unknownCommands: string[] = [];
    const legacyGenericCalls: string[] = [];

    for (const file of files) {
      const content = fs.readFileSync(file, 'utf8');
      for (const match of content.matchAll(/\bcallRpc\(\s*'([a-z0-9_]+)'/g)) {
        if (!tsCmds.has(match[1])) {
          unknownCommands.push(`${path.relative(REPO_ROOT, file)}: ${match[1]}`);
        }
      }
      for (const match of content.matchAll(/\bcallRpc<([^>]+)>\(/g)) {
        // Ignore the function declaration itself inside ipc.ts
        if (!file.endsWith(path.join('src', 'lib', 'ipc.ts'))) {
          legacyGenericCalls.push(`${path.relative(REPO_ROOT, file)}: callRpc<${match[1]}>`);
        }
      }
    }

    expect(unknownCommands).toEqual([]);
    expect(legacyGenericCalls).toEqual([]);
  });
});
