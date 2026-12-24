// `veld` as VS Code tasks. They start the program directly, without a shell, so a path or an
// argument is never interpreted. The language server reports the problems, so no problem matcher
// repeats them.
import * as path from "path";
import * as vscode from "vscode";
import { RUN_COMMANDS, WATCH } from "./cli";

export const TASK_TYPE = "veld";

export interface TaskDefinition extends vscode.TaskDefinition {
  /** `watch`, or the arguments of `veld` separated by spaces. */
  command: string;
  /** The directory to run in, relative to the workspace folder. */
  cwd?: string;
}

function isWatch(command: string): boolean {
  return command === "watch" || command === WATCH.args.join(" ");
}

/**
 * The task of a definition, which may come from the user's `tasks.json`. VS Code compares the
 * definition of the answer with the one it asked for, so it is passed on unchanged.
 */
export function veldTask(
  exe: string,
  definition: TaskDefinition,
  scope: vscode.WorkspaceFolder | vscode.TaskScope | undefined,
): vscode.Task | undefined {
  const command = (definition.command ?? "").trim();
  const folder = typeof scope === "object" ? scope : vscode.workspace.workspaceFolders?.[0];
  if (command === "" || !folder) {
    return undefined;
  }
  const args = isWatch(command) ? WATCH.args : command.split(/\s+/);
  const cwd = path.resolve(folder.uri.fsPath, definition.cwd ?? "");
  const name = definition.cwd ? `${command} (${definition.cwd})` : command;
  const task = new vscode.Task(definition, folder, name, TASK_TYPE, new vscode.ProcessExecution(exe, args, { cwd }), []);
  task.isBackground = isWatch(command);
  task.group = args[0] === "generate" ? vscode.TaskGroup.Build : undefined;
  return task;
}

function definitionIn(folder: vscode.WorkspaceFolder, dir: string, command: string): TaskDefinition {
  const relative = path.relative(folder.uri.fsPath, dir).split(path.sep).join("/");
  return { type: TASK_TYPE, command, ...(relative ? { cwd: relative } : {}) };
}

/** Every command as a task for each project of the workspace. */
export function projectTasks(exe: string, projects: readonly string[]): vscode.Task[] {
  const commands = ["watch", ...RUN_COMMANDS.map((c) => c.args.join(" "))];
  return projects.flatMap((dir) => {
    const folder = vscode.workspace.getWorkspaceFolder(vscode.Uri.file(dir));
    return folder
      ? commands.flatMap((c) => veldTask(exe, definitionIn(folder, dir, c), folder) ?? [])
      : [];
  });
}

/** The task that regenerates the project in `dir` on every change. */
export function watchTask(exe: string, dir: string): vscode.Task {
  const folder = vscode.workspace.getWorkspaceFolder(vscode.Uri.file(dir));
  const task = folder && veldTask(exe, definitionIn(folder, dir, "watch"), folder);
  if (task) {
    return task;
  }
  // A file outside every workspace folder: its project can still be watched.
  const run = new vscode.ProcessExecution(exe, WATCH.args, { cwd: dir });
  const alone = new vscode.Task({ type: TASK_TYPE, command: "watch", cwd: dir }, vscode.TaskScope.Workspace, "watch", TASK_TYPE, run, []);
  alone.isBackground = true;
  return alone;
}
