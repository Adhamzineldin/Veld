// Which directory a command runs in. No `vscode` import (see test/project.test.js).
import * as path from "path";

/** Whether `dir` is `parent` or inside it. */
export function isWithin(dir: string, parent: string): boolean {
  const rel = path.relative(parent, dir);
  return rel === "" || (rel !== ".." && !rel.startsWith(`..${path.sep}`) && !path.isAbsolute(rel));
}

/**
 * The project directories among the directories of all `veld.toml` files. A workspace has one
 * `veld.toml` at its root and one for each member; only the root is a project to choose.
 */
export function projectRoots(dirs: readonly string[]): string[] {
  const sorted = [...new Set(dirs)].sort();
  return sorted.filter((dir) => !sorted.some((other) => other !== dir && isWithin(dir, other)));
}
