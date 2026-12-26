// Runs inside VS Code, against a real `veld lsp`. See run.js.
const assert = require("node:assert");
const { spawnSync } = require("node:child_process");
const fs = require("node:fs");
const path = require("node:path");
const vscode = require("vscode");

const root = vscode.workspace.workspaceFolders[0].uri.fsPath;
const file = (name) => vscode.Uri.file(path.join(root, "contracts", name));
const settings = () => vscode.workspace.getConfiguration("veld");
const call = (command, ...args) => vscode.commands.executeCommand(command, ...args);

/** Waits until `probe` returns something truthy, and returns it. */
async function until(what, probe, timeout = 30_000) {
  const end = Date.now() + timeout;
  for (;;) {
    const value = await probe();
    if (value) return value;
    if (Date.now() > end) assert.fail(`timed out waiting for ${what}`);
    await new Promise((resolve) => setTimeout(resolve, 50));
  }
}

/** The position of `text` in a document. */
function at(doc, text, add = 0) {
  const offset = doc.getText().indexOf(text);
  assert.ok(offset >= 0, text);
  return doc.positionAt(offset + add);
}

async function replace(doc, old, text) {
  const edit = new vscode.WorkspaceEdit();
  edit.replace(doc.uri, new vscode.Range(at(doc, old), at(doc, old, old.length)), text);
  assert.ok(await vscode.workspace.applyEdit(edit));
}

const errors = (uri) => vscode.languages.getDiagnostics(uri).filter((d) => d.severity === vscode.DiagnosticSeverity.Error);

const tests = {
  async "the extension activates and the server answers"() {
    const extension = vscode.extensions.getExtension("adhamzineldin.veld-vscode");
    assert.ok(extension, "the extension is not installed");
    const doc = await vscode.workspace.openTextDocument(file("shop.veld"));
    assert.strictEqual(doc.languageId, "veld");
    await vscode.window.showTextDocument(doc);
    await extension.activate();
    const hover = await until("a hover", async () => {
      const found = await call("vscode.executeHoverProvider", doc.uri, at(doc, "-> Item", 4));
      return found.length > 0 && found;
    });
    assert.match(hover[0].contents.map((c) => c.value).join(), /model Item/);
  },

  async "an error is reported while it is typed, fixed by its quick fix, and cleared"() {
    const doc = await vscode.workspace.openTextDocument(file("shop.veld"));
    await replace(doc, "-> Item", "-> Itm");
    const [error] = await until("the diagnostic", () => errors(doc.uri).length > 0 && errors(doc.uri));
    const code = typeof error.code === "object" ? error.code.value : error.code;
    assert.strictEqual(code, "E0205");
    const actions = await call("vscode.executeCodeActionProvider", doc.uri, error.range);
    const fix = actions.find((a) => a.edit && /Item/.test(a.title));
    assert.ok(fix, JSON.stringify(actions.map((a) => a.title)));
    assert.ok(await vscode.workspace.applyEdit(fix.edit));
    await until("no diagnostics", () => errors(doc.uri).length === 0);
    assert.match(doc.getText(), /-> Item \|/);
  },

  async "definition, references and rename cross files"() {
    const shop = await vscode.workspace.openTextDocument(file("shop.veld"));
    const items = await vscode.workspace.openTextDocument(file("items.veld"));
    const [definition] = await call("vscode.executeDefinitionProvider", shop.uri, at(shop, "-> Item", 4));
    const target = definition.targetUri ?? definition.uri;
    assert.strictEqual(target.fsPath, items.uri.fsPath);
    const references = await call("vscode.executeReferenceProvider", items.uri, at(items, "Item"));
    assert.strictEqual(references.length, 3);

    const edit = await call("vscode.executeDocumentRenameProvider", items.uri, at(items, "price"), "cost");
    assert.ok(await vscode.workspace.applyEdit(edit));
    assert.match(items.getText(), /cost: decimal[^]*rule positive: cost > 0/);
    const model = await call("vscode.executeDocumentRenameProvider", shop.uri, at(shop, "-> Item", 4), "Product");
    assert.ok(await vscode.workspace.applyEdit(model));
    assert.match(items.getText(), /model Product/);
    assert.match(shop.getText(), /use items\.\{Product\}[^]*-> Product/);
    await until("no diagnostics", () => errors(shop.uri).length + errors(items.uri).length === 0);
  },

  async "completion, outline, colours and formatting work"() {
    const items = await vscode.workspace.openTextDocument(file("items.veld"));
    const list = await call("vscode.executeCompletionItemProvider", items.uri, at(items, "decimal"));
    const labels = list.items.map((i) => i.label.label ?? i.label);
    assert.ok(labels.includes("decimal") && labels.includes("uuid"), labels.join());
    const symbols = await call("vscode.executeDocumentSymbolProvider", items.uri);
    assert.deepStrictEqual(symbols.map((s) => s.name), ["Product"]);
    const tokens = await call("vscode.provideDocumentSemanticTokens", items.uri);
    assert.ok(tokens.data.length > 0);
    await replace(items, "  id: uuid", "  id:uuid");
    const edits = await call("vscode.executeFormatDocumentProvider", items.uri, { tabSize: 2, insertSpaces: true });
    const formatted = new vscode.WorkspaceEdit();
    formatted.set(items.uri, edits);
    assert.ok(await vscode.workspace.applyEdit(formatted));
    assert.match(items.getText(), / {2}id: uuid/);
  },

  async "commands save the contracts, run in the project and report the exit code"() {
    // The renames above left both files unsaved, and on disk they are still the old ones.
    assert.ok(vscode.workspace.textDocuments.filter((d) => d.isDirty).length >= 2);
    await vscode.window.showTextDocument(file("shop.veld"));
    assert.strictEqual(await call("veld.validate"), 0);
    assert.match(fs.readFileSync(file("items.veld").fsPath, "utf8"), /model Product/);
    assert.strictEqual(await call("veld.generateDryRun"), 0);
    assert.ok(!fs.existsSync(path.join(root, "generated")), "a dry run writes nothing");
    assert.strictEqual(await call("veld.generate"), 0);
    assert.ok(fs.existsSync(path.join(root, "generated", "index.ts")));
    assert.strictEqual(await call("veld.generateCheck"), 0);
    // A generated file that somebody edited is reported, and never overwritten.
    const index = path.join(root, "generated", "index.ts");
    const generated = fs.readFileSync(index, "utf8");
    fs.appendFileSync(index, "// edited\n");
    assert.strictEqual(await call("veld.generateCheck"), 1);
    assert.strictEqual(await call("veld.generate"), 1);
    assert.strictEqual(fs.readFileSync(index, "utf8"), `${generated}// edited\n`);
    fs.writeFileSync(index, generated);
    assert.strictEqual(await call("veld.generate"), 0);
  },

  async "watching is a task without a shell, and stopping it ends the program"() {
    const tasks = await vscode.tasks.fetchTasks({ type: "veld" });
    const names = tasks.map((t) => t.name).sort();
    assert.ok(names.includes("watch") && names.includes("generate --dry-run"), names.join());
    let pid;
    const started = vscode.tasks.onDidStartTaskProcess((e) => (pid = e.processId));
    await call("veld.watch");
    await until("the watch task", () => pid);
    started.dispose();
    const items = await vscode.workspace.openTextDocument(file("items.veld"));
    const model = path.join(root, "generated", "shop", "models", "items.ts");
    await new Promise((resolve) => setTimeout(resolve, 1000)); // The watcher has started by then.
    await replace(items, "  id: uuid", "  id: uuid\n  colour: string");
    await items.save();
    await until("the new field in the generated model", () => {
      try {
        // Read the published output. The staged copy and backup can vanish during the poll.
        return /\bcolour: string/.test(fs.readFileSync(model, "utf8"));
      } catch (error) {
        if (error.code === "ENOENT") return false;
        throw error;
      }
    });
    const [running] = vscode.tasks.taskExecutions;
    running.terminate();
    await until("the end of the program", () => !alive(pid));
  },

  async "the server follows veld.path, and survives a wrong one"() {
    const shop = await vscode.workspace.openTextDocument(file("shop.veld"));
    const good = settings().get("path");
    const servers = countServers();
    const hovers = () => call("vscode.executeHoverProvider", shop.uri, at(shop, "-> Product", 4));
    await settings().update("path", path.join(root, "missing", "veld"), vscode.ConfigurationTarget.Global);
    await until("the server to stop", async () => (await hovers()).length === 0);
    assert.strictEqual(await call("veld.validate"), undefined);
    // Neither a value of a wrong type, a file that is no program nor a program that waits for ever
    // keeps the next one away, and a check of a saved file does not either.
    await settings().update("path", 5, vscode.ConfigurationTarget.Global);
    const text = path.join(root, "veld-text.exe");
    fs.writeFileSync(text, "exit 127\n", { mode: 0o755 });
    await settings().update("path", text, vscode.ConfigurationTarget.Global);
    await replace(shop, "service ", "// Saved.\nservice ");
    await shop.save();
    assert.strictEqual(await call("veld.validate"), 127);
    const silent = process.platform === "win32" ? path.join(process.env.SystemRoot, "System32", "findstr.exe") : "/usr/bin/grep";
    await settings().update("path", silent, vscode.ConfigurationTarget.Global);
    await settings().update("path", good, vscode.ConfigurationTarget.Global);
    await until("the server to be back", async () => (await hovers()).length > 0, 60_000);
    // Restarts in a row leave one server.
    await Promise.all([1, 2, 3].map(() => call("veld.restartServer")));
    await until("the server to be back", async () => (await hovers()).length > 0);
    assert.strictEqual(countServers(), servers);
  },
};

function alive(pid) {
  try {
    process.kill(pid, 0);
    return true;
  } catch {
    return false;
  }
}

/** The number of `veld lsp` processes this window started. */
function countServers() {
  const out = process.platform === "win32"
    ? spawnSync("powershell", ["-NoProfile", "-Command", `(Get-CimInstance Win32_Process -Filter "ParentProcessId=${process.pid} and Name='veld.exe'" | Measure-Object).Count`], { encoding: "utf8" }).stdout
    : spawnSync("sh", ["-c", `ps -A -o ppid= -o args= | grep -c '^ *${process.pid} .*veld lsp'`], { encoding: "utf8" }).stdout;
  return Number(out.trim());
}

module.exports.run = async () => {
  const failed = [];
  for (const [name, test] of Object.entries(tests)) {
    try {
      await test();
      console.log(`ok   ${name}`);
    } catch (err) {
      failed.push(name);
      console.log(`FAIL ${name}\n${err.stack}`);
    }
  }
  if (failed.length > 0) throw new Error(`${failed.length} of ${Object.keys(tests).length} host tests failed`);
};
