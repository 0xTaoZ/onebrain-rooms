// Run with: pnpm exec tsx src/lib/qrCode.test.ts
//
// The encoder's output was also checked against macOS's own QR decoder
// (CIDetector) for versions 1, 2 and 5–10; these tests pin its shape.

import assert from "node:assert/strict";
import { encodeQrCode, qrCodeSvgPath } from "./qrCode";

const sizeFor = (length: number) => encodeQrCode("a".repeat(length))?.length;

// Smallest version that holds the bytes at level M.
assert.equal(sizeFor(1), 21);
assert.equal(sizeFor(14), 21);
assert.equal(sizeFor(15), 25);
assert.equal(sizeFor(106), 41); // a 100.x address with a 64-character code
assert.equal(sizeFor(107), 45);
assert.equal(sizeFor(213), 57);
assert.equal(encodeQrCode("a".repeat(214)), null);

// Finder patterns sit in three corners, with the light separator ring.
const modules = encodeQrCode("https://100.64.0.1:4433/#pair=" + "0".repeat(64))!;
const n = modules.length;
for (const [x, y] of [
  [0, 0],
  [n - 7, 0],
  [0, n - 7],
]) {
  for (let i = 0; i < 7; i++) {
    assert.equal(modules[y][x + i], true);
    assert.equal(modules[y + 6][x + i], true);
    assert.equal(modules[y + i][x], true);
  }
  assert.equal(modules[y + 1][x + 1], false);
  assert.equal(modules[y + 3][x + 3], true);
}
// The dark module beside the lower-left finder.
assert.equal(modules[n - 8][8], true);

// Same text, same code.
assert.deepEqual(encodeQrCode("OneBrain"), encodeQrCode("OneBrain"));

// The SVG path draws one square per dark module, shifted by the margin.
assert.equal(qrCodeSvgPath([[true, false]], 4), "M4,4h1v1h-1z");

console.log("qrCode: PASS");
