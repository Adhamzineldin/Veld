// Runs suite.js inside real VS Code windows with profiles of their own: `npm run test:host`.
//
//   VELD_BIN           the `veld` program under test (default: target/debug, then PATH)
//   VSCODE_VERSIONS    versions separated by spaces (default: the oldest supported, and stable)
//   VSCODE_TEST_CACHE  where the downloaded VS Code versions are kept
//   VELD_VSIX          test this package, installed, instead of the source directory
const { spawn, spawnSync } = require("node:child_process");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const { pathToFileURL } = require("node:url");
const { downloadAndUnzipVSCode, resolveCliArgsFromVSCodeExecutablePath } = require("@vscode/test-electron");
const { resolveExecutable } = require("./executable.js");
const { findVeld } = require("../../out/launch.js");
const pkg = require("../../package.json");

const extension = path.resolve(__dirname, "../..");
const windows = process.platform === "win32";
const program = windows ? "veld.exe" : "veld";

function veldUnderTest() {
  const target = process.env.CARGO_TARGET_DIR ?? path.resolve(extension, "../../target");
  const built = path.join(target, "debug", program);
  const setting = process.env.VELD_BIN ?? (fs.existsSync(built) ? built : "veld");
  const found = findVeld(setting, extension);
  if (!("exe" in found)) throw new Error(`${found.problem} Set VELD_BIN.`);
  return found.exe;
}

/** The layout of `npm install -g @maayn/veld`, around the program under test. Returns its command. */
function npmInstallation(dir, exe) {
  const target = {
    "linux-x64": "x86_64-unknown-linux-musl",
    "linux-arm64": "aarch64-unknown-linux-musl",
    "darwin-x64": "x86_64-apple-darwin",
    "darwin-arm64": "aarch64-apple-darwin",
    "win32-x64": "x86_64-pc-windows-msvc",
  }[`${process.platform}-${process.arch}`];
  const root = path.join(dir, "node_modules", "@maayn", "veld");
  fs.mkdirSync(path.join(root, "binaries", target), { recursive: true });
  fs.mkdirSync(path.join(root, "bin"));
  fs.copyFileSync(exe, path.join(root, "binaries", target, program));
  const launcher = path.join(root, "bin", "veld.js");
  fs.copyFileSync(path.resolve(extension, "../../distribution/npm/bin/veld.js"), launcher);
  if (windows) {
    const shim = path.join(dir, "veld.cmd");
    fs.writeFileSync(shim, '@ECHO off\r\nnode "%~dp0\\node_modules\\@maayn\\veld\\bin\\veld.js" %*\r\n');
    return shim;
  }
  fs.symlinkSync(launcher, path.join(dir, "veld"));
  return path.join(dir, "veld");
}

/** Runs the suite in one version. Everything it writes is below `dir`. */
async function runIn(version, dir, exe) {
  const downloaded = await downloadAndUnzipVSCode({ version, cachePath: process.env.VSCODE_TEST_CACHE });
  const vscodeExecutablePath = resolveExecutable(downloaded);
  const workspace = path.join(dir, "Café & Co project");
  // `fs.cpSync` of a directory garbles names that are not ASCII on Windows (Node 24).
  for (const name of fs.readdirSync(path.join(__dirname, "workspace"), { recursive: true })) {
    const from = path.join(__dirname, "workspace", name);
    if (fs.statSync(from).isDirectory()) continue;
    fs.mkdirSync(path.dirname(path.join(workspace, name)), { recursive: true });
    fs.copyFileSync(from, path.join(workspace, name));
  }
  const settings = path.join(dir, "user", "User", "settings.json");
  fs.mkdirSync(path.dirname(settings), { recursive: true });
  const veldPath = npmInstallation(path.join(dir, "npm é"), exe);
  fs.writeFileSync(settings, JSON.stringify({ "veld.path": veldPath, "security.workspace.trust.enabled": false, "update.mode": "none", "telemetry.telemetryLevel": "off" }));
  const profile = [`--extensions-dir=${path.join(dir, "ext")}`, `--user-data-dir=${path.join(dir, "user")}`];
  let extensionDevelopmentPath = extension;
  if (process.env.VELD_VSIX) {
    const [cli] = resolveCliArgsFromVSCodeExecutablePath(vscodeExecutablePath);
    const install = ["--install-extension", path.resolve(process.env.VELD_VSIX), ...profile];
    const { status } = spawnSync(windows ? `"${cli}"` : cli, windows ? install.map((a) => `"${a}"`) : install, { stdio: "inherit", shell: windows });
    if (status !== 0) throw new Error("the package cannot be installed");
    // VS Code only runs tests next to an extension under development: an empty one.
    extensionDevelopmentPath = path.join(dir, "empty");
    fs.mkdirSync(extensionDevelopmentPath);
    fs.writeFileSync(path.join(extensionDevelopmentPath, "package.json"), '{"name":"empty","publisher":"test","version":"0.0.1","engines":{"vscode":"*"}}');
  }
  await start(vscodeExecutablePath, [
    ...profile,
    `--extensionDevelopmentPath=${extensionDevelopmentPath}`,
    `--extensionTestsPath=${path.join(__dirname, "suite.js")}`,
    "--disable-workspace-trust",
    "--skip-welcome",
    "--skip-release-notes",
    "--disable-updates",
    "--disable-gpu",
    ...(process.platform === "linux" ? ["--no-sandbox"] : []),
    `--folder-uri=${pathToFileURL(workspace)}`,
  ]);
}

/**
 * Starts VS Code and waits for the suite. `runTests` of the library would put the arguments
 * through a shell on Windows, which splits the workspace path at its `&`.
 */
function start(exe, args) {
  const env = { ...process.env };
  delete env.ELECTRON_RUN_AS_NODE; // Set when this runs in a terminal of VS Code.
  return new Promise((resolve, reject) => {
    const child = spawn(exe, args, { env, stdio: "inherit", timeout: 180_000 });
    child.on("error", reject);
    child.on("close", (code) => (code === 0 ? resolve() : reject(new Error(`VS Code ended with ${code}`))));
  });
}

async function main() {
  const oldest = pkg.engines.vscode.replace(/^\^/, "");
  const versions = (process.env.VSCODE_VERSIONS ?? `${oldest} stable`).split(/\s+/).filter(Boolean);
  const exe = veldUnderTest();
  for (const version of versions) {
    console.log(`\n== VS Code ${version}, ${exe}`);
    // Short, because VS Code opens a socket in the profile and its path may have 103 characters.
    const dir = fs.mkdtempSync(path.join(os.tmpdir(), "vt-"));
    try {
      await runIn(version, dir, exe);
    } finally {
      fs.rmSync(dir, { recursive: true, force: true, maxRetries: 10, retryDelay: 200 });
    }
  }
}

main().catch((err) => {
  console.error(err);
  process.exit(1);
});
