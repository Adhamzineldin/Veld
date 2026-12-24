// Unit tests for running one command at a time. They start real processes (Node itself).
const test = require("node:test");
const assert = require("node:assert");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const { Latest, Runner } = require("../out/runner.js");

const job = (code, args = [], cwd = os.tmpdir()) => {
  const seen = [];
  return { exe: process.execPath, args: ["-e", code, ...args], cwd, onOutput: (t) => seen.push(t), seen };
};

test("arguments and the directory reach the program unchanged", async () => {
  const cwd = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "veld é & ")));
  try {
    const args = ["a b", "&calc", "|", "%PATH%", "!x!", '"q"', "$(id)", "`id`", "^", ""];
    const j = job("console.log(JSON.stringify([process.cwd(), ...process.argv.slice(1)]))", args, cwd);
    const { code, text } = await new Runner().run(j);
    assert.strictEqual(code, 0);
    assert.deepStrictEqual(JSON.parse(text), [cwd, ...args]);
    assert.strictEqual(j.seen.join(""), text);
  } finally {
    fs.rmdirSync(cwd);
  }
});

test("both streams and the exit code are reported, and characters are not split", async () => {
  const code = "const b=Buffer.from('é✗');process.stdout.write(b.subarray(0,1));setTimeout(()=>{process.stdout.write(b.subarray(1));console.error('err');process.exitCode=3},50)";
  const result = await new Runner().run(job(code));
  assert.strictEqual(result.code, 3);
  assert.ok(result.text.includes("é✗") && result.text.includes("err"), result.text);
});

test("a program that does not exist fails without throwing, and the runner is free again", async () => {
  const runner = new Runner();
  const result = await runner.run({ ...job(""), exe: path.join(os.tmpdir(), "no-such-veld") });
  assert.strictEqual(result.code, 127);
  assert.match(result.failure, /ENOENT/);
  assert.strictEqual(runner.busy, false);
  assert.strictEqual((await runner.run(job(""))).code, 0);
});

test("a file that is no program fails without throwing, and the runner is free again", async () => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "veld-"));
  try {
    const exe = path.join(dir, "veld.exe");
    fs.writeFileSync(exe, "exit 127\n", { mode: 0o755 });
    const runner = new Runner();
    const result = await runner.run({ ...job(""), exe });
    assert.strictEqual(result.code, 127);
    // Other systems give such a file to a shell, which runs it.
    assert.ok(result.failure || process.platform !== "win32", "the reason is known");
    assert.strictEqual((await runner.run(job(""))).code, 0);
  } finally {
    fs.rmSync(dir, { recursive: true });
  }
});

test("only one command runs, and cancelling ends its process", async () => {
  const runner = new Runner();
  const j = job("console.log(process.pid);setInterval(()=>{},1000)");
  const started = new Promise((resolve) => (j.onOutput = resolve));
  const running = runner.run(j);
  const pid = Number(await started);
  await assert.rejects(runner.run(job("")), /already running/);
  runner.cancel();
  assert.strictEqual((await running).cancelled, true);
  assert.throws(() => process.kill(pid, 0), "the process is gone");
  assert.strictEqual((await runner.run(job(""))).cancelled, false);
  runner.dispose();
  await assert.rejects(runner.run(job("")));
});

/**
 * A program that starts another one, prints its id and then does `rest`. Node on Windows ends its
 * children with itself, which would hide a missing stop, so they are detached there. Elsewhere that
 * would take them out of the group.
 */
const parent = (child, rest) => {
  const options = { detached: process.platform === "win32" };
  const args = `process.execPath,["-e",${JSON.stringify(child)}],${JSON.stringify({ stdio: "inherit", ...options })}`;
  return job(`const c=require("child_process").spawn(${args});console.log(c.pid);${rest}`);
};

const gone = async (pid) => {
  for (let i = 0; i < 100; i++) {
    try {
      process.kill(pid, 0);
    } catch {
      return true;
    }
    await new Promise((resolve) => setTimeout(resolve, 20));
  }
  return false;
};

test("cancelling ends what the program started as well", async () => {
  const runner = new Runner();
  const j = parent("setTimeout(()=>{},30000)", "");
  const started = new Promise((resolve) => (j.onOutput = resolve));
  const running = runner.run(j);
  const pid = Number(await started);
  const before = Date.now();
  runner.cancel();
  assert.strictEqual((await running).cancelled, true);
  assert.ok(Date.now() - before < 5000);
  assert.ok(await gone(pid), "the program that was started is gone");
  assert.strictEqual(runner.busy, false);
});

test("a command can be cancelled when only a program it left behind has its output", async () => {
  const runner = new Runner();
  const j = parent("setTimeout(()=>{},8000)", "c.unref();setTimeout(()=>process.exit(0),200)");
  const started = new Promise((resolve) => (j.onOutput = resolve));
  const running = runner.run(j);
  const pid = Number(await started);
  await new Promise((resolve) => setTimeout(resolve, 1000));
  assert.strictEqual(runner.busy, true, "the output is still open");
  const before = Date.now();
  runner.cancel();
  assert.strictEqual((await running).cancelled, true);
  assert.ok(Date.now() - before < 3000, "it does not wait for the end of the other program");
  assert.strictEqual((await runner.run(job(""))).code, 0);
  try {
    process.kill(pid);
  } catch {
    // On macOS and Linux it was in the group and is gone.
  }
});

test("disposing waits for the end of the command and of what it started", async () => {
  const runner = new Runner();
  const j = parent("setTimeout(()=>{},30000)", "");
  const started = new Promise((resolve) => (j.onOutput = resolve));
  let ended = false;
  void runner.run(j).then(() => (ended = true));
  const pid = Number(await started);
  await runner.dispose();
  assert.strictEqual(ended, true);
  assert.ok(await gone(pid));
  await assert.rejects(runner.run(job("")));
});

test("of the requests made while a job runs, only the last one runs", async () => {
  const done = [];
  let release;
  const latest = new Latest(async (value) => {
    if (value === 1) await new Promise((resolve) => (release = resolve));
    done.push(value);
  });
  const all = latest.request(1);
  for (const value of [2, 3, 4]) void latest.request(value);
  release();
  await all;
  assert.deepStrictEqual(done, [1, 4]);
  await latest.request(5);
  assert.deepStrictEqual(done, [1, 4, 5]);
});
