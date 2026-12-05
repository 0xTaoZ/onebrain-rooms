const { spawnSync } = require('child_process');

// Libraries every macOS install ships. Anything else (Homebrew, MacPorts, a
// build machine's own paths) is missing on a clean Mac, and dyld then kills
// the backend before it can report anything.
const SYSTEM_PREFIXES = ['/usr/lib/', '/System/Library/'];

function nonSystemLibraries(otoolOutput) {
  return otoolOutput
    .split('\n')
    .slice(1)
    .map((line) => line.trim().replace(/\s+\(compatibility version.*\)$/, ''))
    .filter(Boolean)
    .filter((lib) => !SYSTEM_PREFIXES.some((prefix) => lib.startsWith(prefix)));
}

function assertPortableMacBinary(binPath) {
  if (process.platform !== 'darwin') return;
  const result = spawnSync('otool', ['-L', binPath], { encoding: 'utf8' });
  if (result.status !== 0) {
    throw new Error(`otool -L ${binPath} failed: ${result.stderr}`);
  }
  const problems = nonSystemLibraries(result.stdout);
  if (problems.length > 0) {
    throw new Error(
      `${binPath} links libraries that a clean Mac does not have:\n  ${problems.join('\n  ')}\n` +
        'Link them statically (for example a vendored crate feature) before releasing.'
    );
  }
}

module.exports = { nonSystemLibraries, assertPortableMacBinary };
