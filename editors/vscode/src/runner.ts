// Runs `veld` once and reports what happened. One command runs at a time, because two of them
// could write the same generated files. No `vscode` import (see test/runner.test.js).
import { ChildProcess, ChildProcessWithoutNullStreams, spawn } from "child_process";
import * as path from "path";

export interface Result {
  /** The exit code; 127 when the program could not be started, as shells do. */
  code: number;
  text: string;
  cancelled: boolean;
  /** Why the program could not be started. */
  failure?: string;
}

export interface Job {
  exe: string;
  args: string[];
  cwd: string;
  onOutput(text: string): void;
}

export class Runner {
  /** The running command: its end, and what stops it. */
  private running: { ended: Promise<Result>; stop(): void } | undefined;
  private disposed = false;

  get busy(): boolean {
    return this.running !== undefined;
  }

  /** Runs a job. The caller checks `busy` first. */
  run(job: Job): Promise<Result> {
    if (this.busy || this.disposed) {
      return Promise.reject(new Error("a veld command is already running"));
    }
    let stop = (): void => undefined;
    const ended = new Promise<Result>((resolve) => {
      let text = "";
      let cancelled = false;
      // Its own process group on macOS and Linux, so that the whole group can be stopped.
      const detached = process.platform !== "win32";
      const finish = (code: number, failure?: string): void => resolve({ code, text, cancelled, failure });
      let child: ChildProcessWithoutNullStreams;
      try {
        child = spawn(job.exe, job.args, { cwd: job.cwd, shell: false, windowsHide: true, detached });
      } catch (err) {
        // Most failures are an `error` event, but a file that is no program makes `spawn` throw.
        finish(127, err instanceof Error ? err.message : String(err));
        return;
      }
      const streams = [child.stdout, child.stderr];
      const abandon = (): void => {
        streams.forEach((s) => s.destroy());
        finish(1);
      };
      stop = () => {
        cancelled = true;
        killTree(child);
        // `veld` may be gone already, and only what a hook left behind keeps the output open.
        if (hasExited(child)) {
          abandon();
        }
      };
      const sink = (chunk: string): void => {
        text += chunk;
        job.onOutput(chunk);
      };
      for (const stream of streams) {
        // The stream decodes, so a character split between two chunks arrives whole.
        stream.setEncoding("utf8").on("data", sink);
      }
      // After a failed start there may be no `close`; after a normal one there is no `error`.
      child.on("error", (err) => finish(127, err.message));
      child.on("close", (code) => finish(code ?? 1));
      child.on("exit", () => cancelled && abandon());
    }).finally(() => (this.running = undefined));
    this.running = { ended, stop: () => stop() };
    return ended;
  }

  /** Stops the running command, if there is one. Its `run` resolves as cancelled. */
  cancel(): void {
    this.running?.stop();
  }

  /** Stops the running command for good, and waits for its end. */
  async dispose(): Promise<void> {
    this.disposed = true;
    this.cancel();
    await this.running?.ended;
  }
}

function hasExited(child: ChildProcess): boolean {
  return child.exitCode !== null || child.signalCode !== null;
}

/** Ends a program with everything it started: `veld generate` runs the hooks of the project. */
function killTree(child: ChildProcess): void {
  if (child.pid === undefined) {
    return;
  }
  if (process.platform !== "win32") {
    try {
      process.kill(-child.pid, "SIGTERM");
    } catch {
      child.kill();
    }
    return;
  }
  // Windows has no groups. A tree is found from its root, so the root must still be there.
  if (!hasExited(child)) {
    const taskkill = path.join(process.env.SystemRoot ?? "C:\\Windows", "System32", "taskkill.exe");
    spawn(taskkill, ["/pid", String(child.pid), "/T", "/F"], { stdio: "ignore", windowsHide: true })
      .on("error", () => child.kill())
      .on("exit", (code) => code !== 0 && child.kill());
  }
}

/**
 * Runs a job for the latest of several requests. A file saved while the check of an earlier save
 * still runs is checked afterwards; the saves in between are not, their result would be stale.
 */
export class Latest<T> {
  private waiting: { value: T } | undefined;
  private running = false;

  constructor(private readonly job: (value: T) => Promise<void>) {}

  async request(value: T): Promise<void> {
    this.waiting = { value };
    if (this.running) {
      return;
    }
    this.running = true;
    try {
      for (let next = this.take(); next; next = this.take()) {
        await this.job(next.value);
      }
    } finally {
      this.running = false;
    }
  }

  private take(): { value: T } | undefined {
    const next = this.waiting;
    this.waiting = undefined;
    return next;
  }
}
