// Optional development check. Cargo builds never fetch the TypeScript repository.
import { strict as assert } from 'node:assert';
import { execFileSync } from 'node:child_process';
import { readFileSync, readdirSync } from 'node:fs';
import { relative, resolve } from 'node:path';

const source = resolve(process.env.OAR_REFERENCE_SOURCE || '.work/upstream/packages/oar');
const root = resolve(source, '../..');
const git = (...args) => execFileSync('git', ['-C', root, ...args], { encoding: 'utf8' }).trim();
const read = path => readFileSync(path, 'utf8');
const revision = read('src/catalog.rs').match(/UPSTREAM_COMMIT: &str = "([0-9a-f]{40})"/)[1];
const version = read('Cargo.toml').match(/^version = "([^"]+)"$/m)[1];
assert.equal(git('rev-parse', 'HEAD'), revision, 'Unexpected upstream revision');
for (const pkg of ['oar', 'cli']) {
  const manifest = JSON.parse(read(resolve(root, 'packages', pkg, 'package.json')));
  assert.equal(manifest.version, version, `Version mismatch in packages/${pkg}`);
}

// Compare Git blobs to avoid checkout-specific line ending conversions.
const tree = new Map(git('ls-tree', '-r', revision, 'packages/oar/assets', 'tests', 'experiments')
  .split('\n').map(line => {
    const [meta, name] = line.split('\t');
    return [name, meta.split(' ')[2]];
  }));
function verify(local, prefix) {
  const files = readdirSync(local, { recursive: true, withFileTypes: true })
    .filter(entry => entry.isFile()).map(entry => resolve(entry.parentPath, entry.name));
  const hashes = execFileSync('git', ['hash-object', '--no-filters', '--stdin-paths'], {
    input: files.join('\n') + '\n', encoding: 'utf8',
  }).trim().split('\n');
  for (const [index, file] of files.entries()) {
    const path = prefix + relative(local, file).replaceAll('\\', '/');
    assert.equal(hashes[index], tree.get(path), `Unexpected or modified upstream file ${path}`);
  }
  return files.length;
}
const assets = verify('assets/upstream', 'packages/oar/assets/');
const tests = verify('tests/upstream', '');
assert.equal(assets, [...tree.keys()].filter(key => key.startsWith('packages/oar/assets/')).length,
  'Missing upstream assets');
assert.ok(tests > 0, 'Missing upstream fixtures');
console.log(`OAR ${version} at ${revision} matches ${assets} assets and ${tests} test files.`);
