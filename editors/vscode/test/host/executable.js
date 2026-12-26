// The test-electron downloader may return the legacy MacOS/Electron path for a newer bundle.
const { execFileSync } = require("node:child_process");
const fs = require("node:fs");
const path = require("node:path");

function readBundleExecutable(plist) {
  return execFileSync("/usr/libexec/PlistBuddy", ["-c", "Print :CFBundleExecutable", plist], {
    encoding: "utf8",
  }).trim();
}

function resolveExecutable(expected, platform = process.platform, readExecutable = readBundleExecutable) {
  if (platform !== "darwin" || fs.existsSync(expected)) return expected;

  const executableDir = path.dirname(expected);
  const name = readExecutable(path.resolve(executableDir, "../Info.plist"));
  if (!name || name === "." || name === ".." || path.basename(name) !== name) {
    throw new Error("The VS Code bundle has an invalid CFBundleExecutable");
  }

  const actual = path.join(executableDir, name);
  if (!fs.statSync(actual, { throwIfNoEntry: false })?.isFile()) {
    throw new Error("The VS Code bundle executable is missing: " + actual);
  }
  return actual;
}

module.exports = { resolveExecutable };
