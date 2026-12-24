// The VS Code client. Language features live in `veld lsp`; this adds the CLI commands, the tasks,
// an output channel and a status-bar item, and keeps the server running.
import * as path from "path";
import * as vscode from "vscode";
import { CloseAction, ErrorHandler, LanguageClient } from "vscode-languageclient/node";
import { EXPORT_FORMATS, RUN_COMMANDS, VeldCommand, displayCommand, exportArgs, exportFileName, failureDetail } from "./cli";
import { Found, NEEDS_V2, findVeld, isOutdated } from "./launch";
import { Queue, within } from "./lifecycle";
import { projectRoots } from "./project";
import { Latest, Result, Runner } from "./runner";
import { TASK_TYPE, TaskDefinition, projectTasks, veldTask, watchTask } from "./tasks";

const VALIDATE = RUN_COMMANDS[0];
/** The server answers before it reads a contract, so only a program that is not Veld takes longer. */
const START_LIMIT_MS = 20_000;

/** Everything that lives as long as the extension does. */
class Extension implements vscode.Disposable {
  private readonly output = vscode.window.createOutputChannel("Veld");
  private readonly status = vscode.window.createStatusBarItem(vscode.StatusBarAlignment.Left, 0);
  private readonly runner = new Runner();
  private readonly savedChecks = new Latest<string>((dir) => this.checkSaved(dir));
  private client: LanguageClient | undefined;
  /** A command the user asked for is running, or about to. */
  private commanded = false;
  /** The check of a saved file, while it runs. */
  private savedCheck: Promise<unknown> | undefined;
  /** Starts and stops one after the other: a client cannot be stopped while it starts. */
  private readonly lifecycle = new Queue();

  constructor() {
    this.status.command = VALIDATE.id;
    this.setStatus("$(symbol-structure) Veld", "Validate the contracts (veld check)");
  }

  // ---- the program ---------------------------------------------------------------------------

  private find(): Found {
    // Settings are written by hand, and VS Code passes on a value of a wrong type.
    const setting = vscode.workspace.getConfiguration("veld").get<unknown>("path");
    const wanted = typeof setting === "string" ? setting : undefined;
    return findVeld(wanted, vscode.workspace.workspaceFolders?.[0]?.uri.fsPath);
  }

  /** The program, after telling the user what is wrong when there is none. */
  private program(): string | undefined {
    const found = this.find();
    if ("exe" in found) {
      return found.exe;
    }
    this.output.appendLine(found.problem);
    void this.offerSettings(`${found.problem} Install Veld or set "veld.path".`);
    return undefined;
  }

  private async offerSettings(message: string): Promise<void> {
    const open = "Open Settings";
    if ((await vscode.window.showErrorMessage(message, open)) === open) {
      await vscode.commands.executeCommand("workbench.action.openSettings", "veld.path");
    }
  }

  // ---- the language server -------------------------------------------------------------------

  /** Starts the server, or starts it again with the present settings. */
  restart(): Promise<void> {
    return this.lifecycle.run(async () => {
      await this.stopClient();
      await this.startClient();
    });
  }

  private async stopClient(): Promise<void> {
    const old = this.client;
    this.client = undefined;
    // A server that already died cannot answer `shutdown`; there is nothing left to stop then.
    await old?.dispose().catch(() => undefined);
  }

  private async startClient(): Promise<void> {
    const command = this.program();
    if (!command) {
      return;
    }
    let givenUp = false;
    const errorHandler: ErrorHandler = {
      error: (...args) => usual.error(...args),
      closed: () => (givenUp ? { action: CloseAction.DoNotRestart, handled: true } : usual.closed()),
    };
    const client = new LanguageClient(
      "veld",
      "Veld Language Server",
      { command, args: ["lsp"] },
      // The server asks for the files it wants to be told about.
      { documentSelector: [{ scheme: "file", language: "veld" }], errorHandler },
    );
    const usual = client.createDefaultErrorHandler();
    this.client = client;
    try {
      await within(client.start(), START_LIMIT_MS);
    } catch (err) {
      givenUp = true;
      await this.stopClient();
      const detail = err instanceof Error ? err.message : String(err);
      this.output.appendLine(`Could not start \`${command} lsp\`: ${detail}`);
      void this.offerSettings(`Could not start \`veld lsp\` (${detail}). Install Veld or set "veld.path".`);
      return;
    }
    const version = client.initializeResult?.serverInfo?.version;
    if (isOutdated(version)) {
      void this.offerSettings(`\`${command}\` is Veld ${version ?? "1"}. ${NEEDS_V2}`);
    }
  }

  // ---- commands ------------------------------------------------------------------------------

  /**
   * The directory to run `veld` in: the one of the active Veld file, else the only (or a picked)
   * project, else the first workspace folder. `veld` itself searches upward for `veld.toml`.
   */
  private async projectDir(): Promise<string | undefined> {
    const active = vscode.window.activeTextEditor?.document;
    if (active?.uri.scheme === "file" && /(\.veld|[\\/]veld\.toml)$/.test(active.fileName)) {
      return path.dirname(active.fileName);
    }
    const roots = await findProjects();
    if (roots.length > 1) {
      const items = roots.map((dir) => ({ label: vscode.workspace.asRelativePath(dir), dir }));
      return (await vscode.window.showQuickPick(items, { placeHolder: "Which Veld project?" }))?.dir;
    }
    const dir = roots[0] ?? vscode.workspace.workspaceFolders?.[0]?.uri.fsPath;
    if (!dir) {
      void vscode.window.showErrorMessage("Open a folder that contains a veld.toml first.");
    }
    return dir;
  }

  /** Runs `veld <args>` and streams its output into the channel. */
  private async runVeld(exe: string, args: string[], cwd: string): Promise<Result> {
    this.output.appendLine(displayCommand(exe, args));
    const onOutput = (text: string): void => this.output.append(text);
    const result = await this.runner.run({ exe, args: ["--no-color", ...args], cwd, onOutput });
    if (result.failure) {
      const message = `Could not run \`${exe}\` (${result.failure}).`;
      this.output.appendLine(message);
      void this.offerSettings(`${message} Install Veld or set "veld.path".`);
    }
    this.output.appendLine(result.cancelled ? "Cancelled." : "");
    return result;
  }

  /** Runs a command the user asked for: with a cancel button, and a message at the end. */
  private async runWithProgress(args: string[], cwd: string): Promise<Result | undefined> {
    const exe = this.program();
    if (!exe) {
      return undefined;
    }
    if (this.commanded) {
      void vscode.window.showInformationMessage("Veld is already running a command.");
      return undefined;
    }
    this.commanded = true;
    try {
      await saveContracts();
      // A check of a saved file gives way.
      this.runner.cancel();
      await this.savedCheck;
      return await this.runVisibly(exe, args, cwd);
    } finally {
      this.commanded = false;
    }
  }

  private async runVisibly(exe: string, args: string[], cwd: string): Promise<Result> {
    this.output.show(true);
    const title = `veld ${args.join(" ")}`;
    this.setStatus("$(sync~spin) Veld", `Running ${title}`);
    const result = await vscode.window.withProgress(
      { location: vscode.ProgressLocation.Notification, title, cancellable: true },
      (_, token) => {
        token.onCancellationRequested(() => this.runner.cancel());
        return this.runVeld(exe, args, cwd);
      },
    );
    this.report(title, result);
    return result;
  }

  /** Shows how a command ended in the status bar. */
  private report(title: string, { code, text, cancelled }: Result): void {
    if (cancelled) {
      this.setStatus("$(symbol-structure) Veld", `${title} was cancelled`);
    } else if (code === 0) {
      this.setStatus("$(check) Veld", `${title} succeeded`);
    } else {
      this.setStatus("$(error) Veld", `${title} failed: ${failureDetail(code, text)}`, true);
    }
  }

  async run(command: VeldCommand): Promise<number | undefined> {
    const cwd = await this.projectDir();
    const result = cwd && (await this.runWithProgress(command.args, cwd));
    if (!result) {
      return undefined;
    }
    const title = `veld ${command.args.join(" ")}`;
    if (result.code === 0) {
      void vscode.window.showInformationMessage(`${title} succeeded.`);
    } else if (!result.cancelled && !result.failure) {
      const detail = failureDetail(result.code, result.text);
      void vscode.window.showErrorMessage(`${title} failed (${detail}). See the Veld output.`);
    }
    return result.code;
  }

  async export(format: string | undefined): Promise<void> {
    const chosen = format ?? (await vscode.window.showQuickPick([...EXPORT_FORMATS], { placeHolder: "Export format" }));
    const cwd = chosen && (await this.projectDir());
    if (!chosen || !cwd) {
      return;
    }
    const target = await vscode.window.showSaveDialog({
      defaultUri: vscode.Uri.file(path.join(cwd, exportFileName(chosen))),
      saveLabel: `Export ${chosen}`,
    });
    if (!target) {
      return;
    }
    const result = await this.runWithProgress(exportArgs(chosen, target.fsPath), cwd);
    if (result?.code === 0) {
      await vscode.window.showTextDocument(target);
    } else if (result && !result.cancelled && !result.failure) {
      void vscode.window.showErrorMessage(`veld export ${chosen} failed. See the Veld output.`);
    }
  }

  /** Watching is a task, so it has a terminal that shows it and can stop it. */
  async watch(): Promise<void> {
    const exe = this.program();
    const cwd = exe && (await this.projectDir());
    if (exe && cwd) {
      await saveContracts();
      await vscode.tasks.executeTask(watchTask(exe, cwd));
    }
  }

  // ---- checking on save ----------------------------------------------------------------------

  /** Checks the project of a saved file, which need not be the one in the active editor. */
  onSave(doc: vscode.TextDocument): void {
    const enabled = vscode.workspace.getConfiguration("veld").get<boolean>("validateOnSave", true);
    if (enabled && doc.languageId === "veld" && doc.uri.scheme === "file") {
      void this.savedChecks.request(path.dirname(doc.fileName));
    }
  }

  /** Nobody asked for this check, so it only shows in the status bar and gives way to a command. */
  private async checkSaved(dir: string): Promise<void> {
    const found = this.find();
    if (this.commanded || !("exe" in found)) {
      return;
    }
    const title = `veld ${VALIDATE.args.join(" ")}`;
    this.setStatus("$(sync~spin) Veld", `Running ${title}`);
    const check = this.runVeld(found.exe, VALIDATE.args, dir);
    this.savedCheck = check;
    this.report(title, await check);
    this.savedCheck = undefined;
  }

  private setStatus(text: string, tooltip: string, failed = false): void {
    this.status.text = text;
    this.status.tooltip = tooltip;
    this.status.backgroundColor = failed ? new vscode.ThemeColor("statusBarItem.errorBackground") : undefined;
    this.status.show();
  }

  // ---- registration --------------------------------------------------------------------------

  register(sub: vscode.Disposable[]): void {
    const command = (id: string, run: () => unknown): void => {
      sub.push(vscode.commands.registerCommand(id, run));
    };
    for (const c of RUN_COMMANDS) {
      command(c.id, () => this.run(c));
    }
    command("veld.exportOpenapi", () => this.export("openapi"));
    command("veld.export", () => this.export(undefined));
    command("veld.watch", () => this.watch());
    command("veld.restartServer", () => this.restart());
    command("veld.showOutput", () => this.output.show());
    sub.push(
      vscode.tasks.registerTaskProvider(TASK_TYPE, {
        provideTasks: async () => {
          const found = this.find();
          return "exe" in found ? projectTasks(found.exe, await findProjects()) : [];
        },
        resolveTask: (task) => {
          const found = this.find();
          return "exe" in found ? veldTask(found.exe, task.definition as TaskDefinition, task.scope) : undefined;
        },
      }),
      vscode.workspace.onDidSaveTextDocument((doc) => this.onSave(doc)),
      vscode.workspace.onDidChangeConfiguration((e) => {
        if (e.affectsConfiguration("veld.path")) {
          void this.restart();
        }
      }),
    );
  }

  /** Ends the running command and the server. VS Code waits for this when it closes. */
  async stop(): Promise<void> {
    await Promise.all([this.runner.dispose(), this.lifecycle.run(() => this.stopClient())]);
  }

  dispose(): void {
    void this.runner.dispose();
    vscode.Disposable.from(this.output, this.status).dispose();
  }
}

/** Saves the changed contracts: `veld` reads files, and a rename leaves several of them unsaved. */
async function saveContracts(): Promise<void> {
  const changed = vscode.workspace.textDocuments.filter(
    (d) => d.isDirty && d.uri.scheme === "file" && /(\.veld|[\\/]veld\.toml)$/.test(d.fileName),
  );
  await Promise.all(changed.map((d) => d.save()));
}

async function findProjects(): Promise<string[]> {
  const configs = await vscode.workspace.findFiles("**/veld.toml", "**/node_modules/**", 200);
  return projectRoots(configs.map((c) => path.dirname(c.fsPath)));
}

let extension: Extension | undefined;

export function activate(context: vscode.ExtensionContext): void {
  extension = new Extension();
  context.subscriptions.push(extension);
  extension.register(context.subscriptions);
  // Not awaited: the commands work while the server starts, and also when it cannot.
  void extension.restart();
}

export async function deactivate(): Promise<void> {
  await extension?.stop();
}
