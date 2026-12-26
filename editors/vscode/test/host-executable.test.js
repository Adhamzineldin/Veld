const assert = require("node:assert/strict");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const test = require("node:test");
const { resolveExecutable } = require("./host/executable.js");

function macBundle(t) {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "veld-vscode-bundle-"));
  t.after(() => fs.rmSync(root, { recursive: true }));
  const contents = path.join(root, "Visual Studio Code.app", "Contents");
  const macOS = path.join(contents, "MacOS");
  fs.mkdirSync(macOS, { recursive: true });
  return { expected: path.join(macOS, "Electron"), macOS, contents };
}

test("a current VS Code bundle uses the executable named in Info.plist", (t) => {
  const { expected, macOS, contents } = macBundle(t);
  const actual = path.join(macOS, "Code");
  fs.writeFileSync(actual, "");
  assert.equal(resolveExecutable(expected, "darwin", (plist) => {
    assert.equal(plist, path.join(contents, "Info.plist"));
    return "Code";
  }), actual);
});

test("VS Code keeps the existing executable path on the minimum macOS version", (t) => {
  const { expected } = macBundle(t);
  fs.writeFileSync(expected, "");
  assert.equal(resolveExecutable(expected, "darwin", () => assert.fail("plist lookup")), expected);
});

test("a macOS bundle with a missing or invalid executable fails before launch", (t) => {
  const { expected } = macBundle(t);
  assert.throws(() => resolveExecutable(expected, "darwin", () => "Code"), /executable is missing/);
  assert.throws(() => resolveExecutable(expected, "darwin", () => "../outside"), /invalid CFBundleExecutable/);
});

test("the host launcher leaves non-macOS executable paths intact", () => {
  for (const platform of ["linux", "win32"]) {
    assert.equal(resolveExecutable("expected", platform, () => assert.fail("plist lookup")), "expected");
  }
});
