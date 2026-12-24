// Unit tests for finding the Veld program. The file system is a map, so Windows, macOS and Linux
// layouts are all tested on every machine.
const test = require("node:test");
const assert = require("node:assert");
const { findVeld, isOutdated } = require("../out/launch.js");

function host(platform, arch, files, env = {}, links = {}) {
  return {
    platform,
    arch,
    env,
    home: platform === "win32" ? "C:\\Users\\Ann" : "/home/ann",
    isFile: (f) => f in files || f in links,
    readFile: (f) => {
      if (!(f in files)) throw new Error(`ENOENT ${f}`);
      return files[f];
    },
    realPath: (f) => links[f] ?? f,
  };
}
const windows = (files, env) => host("win32", "x64", files, env);

const NPM = String.raw`C:\Users\Ann\AppData\Roaming\npm`;
const PKG = String.raw`${NPM}\node_modules\@maayn\veld`;
const NATIVE = String.raw`${PKG}\binaries\x86_64-pc-windows-msvc\veld.exe`;
// The last line of the file that npm 10 writes.
const shim = (target) => `@ECHO off\r\nSETLOCAL\r\n"%_prog%"  "%dp0%\\${target}" %*\r\n`;
const GLOBAL_SHIM = shim(String.raw`node_modules\@maayn\veld\bin\veld.js`);
const globalInstall = {
  [String.raw`${NPM}\veld`]: "#!/bin/sh",
  [String.raw`${NPM}\veld.cmd`]: GLOBAL_SHIM,
  [String.raw`${NPM}\veld.ps1`]: "",
  [NATIVE]: "",
};

test("on Windows an npm installation resolves to its native program, not to the script", () => {
  const h = windows(globalInstall, { Path: String.raw`C:\Windows;${NPM}` });
  for (const setting of [undefined, "", "  ", "veld"]) {
    assert.deepStrictEqual(findVeld(setting, undefined, h), { exe: NATIVE });
  }
  // The same file named outright, also as the Windows Explorer copies it.
  for (const setting of [String.raw`${NPM}\veld.cmd`, String.raw`${NPM}\veld`, String.raw`"${NPM}\veld.cmd"`]) {
    assert.deepStrictEqual(findVeld(setting, undefined, h), { exe: NATIVE }, setting);
  }
});

test("a local npm or pnpm installation is found from the workspace folder", () => {
  const app = String.raw`D:\Work Projects\Café & Co`;
  const exe = String.raw`${app}\node_modules\@maayn\veld\binaries\x86_64-pc-windows-msvc\veld.exe`;
  for (const line of [shim(String.raw`..\@maayn\veld\bin\veld.js`), String.raw`"%~dp0\..\@maayn\veld\bin\veld.js" %*`]) {
    const h = windows({ [String.raw`${app}\node_modules\.bin\veld.cmd`]: line, [exe]: "" });
    assert.deepStrictEqual(findVeld("./node_modules/.bin/veld", app, h), { exe });
  }
});

test("PATH is searched in order, and a program goes before a script in one directory", () => {
  const files = { ...globalInstall, "C:\\tools\\veld.exe": "", [String.raw`${NPM}\veld.exe`]: "" };
  const found = (Path) => findVeld("veld", undefined, windows(files, { Path }));
  assert.deepStrictEqual(found(`C:\\tools;${NPM}`), { exe: "C:\\tools\\veld.exe" });
  assert.deepStrictEqual(found(`${NPM};C:\\tools`), { exe: String.raw`${NPM}\veld.exe` });
  assert.deepStrictEqual(found(`"C:\\tools";;`), { exe: "C:\\tools\\veld.exe" });
});

test("a program in the opened folder is never found through PATH", () => {
  const h = windows({ "C:\\repo\\veld.exe": "", "veld.exe": "", ".\\veld.exe": "" }, { PATH: ".;;C:\\Windows" });
  assert.match(findVeld("veld", "C:\\repo", h).problem, /not found on PATH/);
  const unix = host("linux", "x64", { "/repo/veld": "", "./veld": "" }, { PATH: ".::/usr/bin" });
  assert.match(findVeld("veld", "/repo", unix).problem, /not found on PATH/);
});

test("a path is used as it is written: spaces, Unicode, shell characters, ~ and relative", () => {
  for (const exe of [String.raw`C:\Program Files\Veld Édition\veld.exe`, String.raw`C:\a & b\100%\c!^\veld.exe`]) {
    assert.deepStrictEqual(findVeld(` ${exe} `, undefined, windows({ [exe]: "" })), { exe });
  }
  const unix = host("linux", "x64", { "/home/ann/bin/veld": "", "/repo/tools/veld": "" });
  assert.deepStrictEqual(findVeld("~/bin/veld", undefined, unix), { exe: "/home/ann/bin/veld" });
  assert.deepStrictEqual(findVeld("tools/veld", "/repo", unix), { exe: "/repo/tools/veld" });
  assert.match(findVeld("tools/veld", undefined, unix).problem, /no such file/);
});

test("on macOS and Linux the npm link resolves to the native program, and other links stay", () => {
  const root = "/usr/local/lib/node_modules/@maayn/veld";
  const exe = `${root}/binaries/aarch64-apple-darwin/veld`;
  const links = { "/usr/local/bin/veld": `${root}/bin/veld.js`, "/opt/homebrew/bin/veld": "/opt/homebrew/Cellar/veld/2.0.0/bin/veld" };
  const at = (PATH) => findVeld("veld", undefined, host("darwin", "arm64", { [exe]: "" }, { PATH }, links));
  assert.deepStrictEqual(at("/usr/bin:/usr/local/bin"), { exe });
  assert.deepStrictEqual(at("/opt/homebrew/bin"), { exe: "/opt/homebrew/bin/veld" });
});

test("what cannot be started is explained", () => {
  const PATH = NPM;
  const without = (extra) => {
    const { [NATIVE]: _, ...files } = globalInstall;
    return findVeld("veld", undefined, windows({ ...files, ...extra }, { PATH })).problem;
  };
  assert.match(without({}), /npm rebuild @maayn\/veld/);
  assert.match(without({ [String.raw`${PKG}\package.json`]: '{"version":"2.0.0"}' }), /npm rebuild/);
  // Veld 1 put its programs elsewhere.
  assert.match(without({ [String.raw`${PKG}\package.json`]: '{"version":"0.3.21"}' }), /is Veld 0\.3\.21.*needs Veld 2/);
  const script = String.raw`C:\tools\veld.cmd`;
  const locked = windows({ [script]: "" });
  locked.readFile = () => {
    throw new Error("EPERM");
  };
  assert.match(findVeld(script, undefined, locked).problem, /is a script/);
  assert.match(findVeld(script, undefined, windows({ [script]: "@my-veld %*" })).problem, /is a script/);
  for (const setting of [5, true, ["veld"]]) {
    assert.match(findVeld(setting, undefined, host("linux", "x64", {})).problem, /not a text in quotes/);
  }
  assert.match(findVeld("/nope/veld", undefined, host("linux", "x64", {})).problem, /`\/nope\/veld`.*no such file/);
});

test("versions before 2 are outdated, prereleases of 2 are not", () => {
  for (const old of [undefined, "", "0.3.21", "1.9.0"]) assert.ok(isOutdated(old), String(old));
  for (const ok of ["2.0.0-beta.1", "v2.1.0", "10.0.0"]) assert.ok(!isOutdated(ok), ok);
});
