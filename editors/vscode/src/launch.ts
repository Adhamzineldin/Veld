// Finds the program behind the `veld.path` setting. The language server, the commands and the
// tasks all start what this returns, so they cannot disagree about which Veld runs. No `vscode`
// import: it is unit tested with plain Node (see test/launch.test.js).
//
// The answer is always the absolute path of a native executable, started without a shell:
// - `spawn` cannot start the `veld.cmd` that npm installs on Windows, and going through `cmd.exe`
//   would interpret `&`, `|` and `%` in file names;
// - the npm launcher runs the native program as a child of its own, which would outlive a stop;
// - Windows looks for a bare name in the current directory first, so a `veld.exe` in an opened
//   folder would be started instead of the installed one.
import * as fs from "fs";
import * as os from "os";
import * as path from "path";

/** What the search reads from the machine. Tests replace it. */
export interface Host {
  platform: NodeJS.Platform;
  arch: string;
  env: NodeJS.ProcessEnv;
  home: string;
  isFile(file: string): boolean;
  readFile(file: string): string;
  /** The file behind symbolic links. */
  realPath(file: string): string;
}

export const machine: Host = {
  platform: process.platform,
  arch: process.arch,
  env: process.env,
  home: os.homedir(),
  isFile: (file) => {
    try {
      return fs.statSync(file).isFile();
    } catch {
      return false;
    }
  },
  readFile: (file) => fs.readFileSync(file, "utf8"),
  realPath: (file) => {
    try {
      return fs.realpathSync(file);
    } catch {
      return file;
    }
  },
};

/** The program to start, or why there is none, in words for the user. */
export type Found = { exe: string } | { problem: string };

/** The platform directories of the npm package, by `platform-arch` (distribution/npm/install.js). */
const NPM_TARGETS: Readonly<Record<string, string>> = {
  "linux-x64": "x86_64-unknown-linux-musl",
  "linux-arm64": "aarch64-unknown-linux-musl",
  "darwin-x64": "x86_64-apple-darwin",
  "darwin-arm64": "aarch64-apple-darwin",
  "win32-x64": "x86_64-pc-windows-msvc",
};

const NPM_LAUNCHER = /[\\/]bin[\\/]veld\.js$/;

/**
 * Finds the executable for the `veld.path` setting. Blank means `veld` on PATH, a name is looked
 * up on PATH, and a path is used as it is: relative to `base` (the workspace folder), or to the
 * home directory after `~`.
 */
export function findVeld(setting: unknown, base: string | undefined, host: Host = machine): Found {
  // Settings are written by hand, and VS Code passes on a value of a wrong type.
  if (setting !== undefined && setting !== null && typeof setting !== "string") {
    return { problem: `\`veld.path\` is \`${JSON.stringify(setting)}\`, which is not a text in quotes.` };
  }
  const wanted = unquoted((setting ?? "").trim()) || "veld";
  const p = pathOf(host);
  const isPath = /[\\/]/.test(wanted) || p.isAbsolute(wanted);
  const file = isPath ? atPath(wanted, base, host) : onPath(wanted, host);
  if (!file) {
    return {
      problem: isPath
        ? `\`veld.path\` is \`${wanted}\`, and there is no such file.`
        : `\`${wanted}\` was not found on PATH.`,
    };
  }
  return native(file, host);
}

/** A path pasted from Windows Explorer comes in quotes. */
function unquoted(value: string): string {
  return /^"[^"]*"$/.test(value) ? value.slice(1, -1).trim() : value;
}

function pathOf(host: Host): path.PlatformPath {
  return host.platform === "win32" ? path.win32 : path.posix;
}

/** The files a name can stand for. Windows adds an extension; a native program goes first. */
function spellings(file: string, host: Host): string[] {
  if (host.platform !== "win32" || /\.(exe|cmd|bat|ps1)$/i.test(file)) {
    return [file];
  }
  return [`${file}.exe`, `${file}.cmd`, `${file}.bat`];
}

function atPath(wanted: string, base: string | undefined, host: Host): string | undefined {
  const p = pathOf(host);
  const expanded = /^~[\\/]/.test(wanted) ? p.join(host.home, wanted.slice(2)) : wanted;
  if (!p.isAbsolute(expanded) && base === undefined) {
    return undefined;
  }
  const file = p.isAbsolute(expanded) ? p.normalize(expanded) : p.resolve(base ?? "", expanded);
  return spellings(file, host).find((f) => host.isFile(f));
}

function onPath(name: string, host: Host): string | undefined {
  const p = pathOf(host);
  // Windows spells the variable `Path`, and a copied environment is case-sensitive.
  const key = Object.keys(host.env).find((k) => k.toUpperCase() === "PATH");
  const entries = (key ? host.env[key] ?? "" : "").split(p.delimiter).map(unquoted);
  // A relative entry would find a program inside the opened folder.
  for (const dir of entries.filter((d) => p.isAbsolute(d))) {
    const found = spellings(p.join(dir, name), host).find((f) => host.isFile(f));
    if (found) {
      return found;
    }
  }
  return undefined;
}

/** The native program that `file` is or starts. */
function native(file: string, host: Host): Found {
  const isScript = host.platform === "win32" && !/\.exe$/i.test(file);
  const launcher = isScript ? shimTarget(file, host) : host.realPath(file);
  if (launcher && NPM_LAUNCHER.test(launcher)) {
    return npmBinary(launcher, host);
  }
  if (isScript) {
    return {
      problem: `\`${file}\` is a script, and Veld is only started as a program. Set \`veld.path\` to a \`veld.exe\`.`,
    };
  }
  return { exe: file };
}

/** The `veld.js` that a `veld.cmd` written by npm, pnpm or yarn runs. */
function shimTarget(shim: string, host: Host): string | undefined {
  let text: string;
  try {
    text = host.readFile(shim);
  } catch {
    return undefined; // It cannot be read, so it is a script like any other.
  }
  // They all name it relative to themselves: "%dp0%\node_modules\@maayn\veld\bin\veld.js".
  const named = /"%(?:~dp0|dp0%)[\\/]*([^"%]+[\\/]bin[\\/]veld\.js)"/i.exec(text);
  return named ? path.win32.resolve(path.win32.dirname(shim), named[1]) : undefined;
}

/** The program inside the npm package that holds `launcher`, in the order the launcher uses. */
function npmBinary(launcher: string, host: Host): Found {
  const p = pathOf(host);
  const root = p.resolve(p.dirname(launcher), "..");
  const name = host.platform === "win32" ? "veld.exe" : "veld";
  const target = NPM_TARGETS[`${host.platform}-${host.arch}`];
  const places = [...(target ? [p.join(root, "binaries", target, name)] : []), p.join(root, name)];
  const exe = places.find((f) => host.isFile(f));
  if (exe) {
    return { exe };
  }
  const version = npmVersion(p.join(root, "package.json"), host);
  if (version !== undefined && isOutdated(version)) {
    return { problem: `The npm package in \`${root}\` is Veld ${version}. ${NEEDS_V2}` };
  }
  return { problem: `The npm package in \`${root}\` has no program for this computer. Run \`npm rebuild @maayn/veld\`.` };
}

function npmVersion(manifest: string, host: Host): string | undefined {
  try {
    const { version } = JSON.parse(host.readFile(manifest)) as { version?: unknown };
    return typeof version === "string" ? version : undefined;
  } catch {
    return undefined;
  }
}

export const NEEDS_V2 = "This extension needs Veld 2 or later.";

/** Whether a version is one whose language server this extension cannot use. */
export function isOutdated(version: string | undefined): boolean {
  const major = /^v?(\d+)\./.exec(version ?? "");
  return !major || Number(major[1]) < 2;
}
