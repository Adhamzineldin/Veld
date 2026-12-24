// Runs `veld` once and reports what happened. One command runs at a time, because two of them
// could write the same generated files. No `vscode` import (see test/runner.test.js).
import { ChildProcess, spawn } from "child_process";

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
  private child: ChildProcess | undefined;
  private cancelled = false;
  private disposed = false;

  get busy(): boolean {
    return this.child !== undefined;
  }

  /** Runs a job. The caller checks `busy` first. */
  run(job: Job): Promise<Result> {
    if (this.busy || this.disposed) {
      return Promise.reject(new Error("a veld command is already running"));
    }
    this.cancelled = false;
    return new Promise((resolve) => {
      let text = "";
      const finish = (code: number, failure?: string): void => {
        this.child = undefined;
        resolve({ code, text, cancelled: this.cancelled, failure });
      };
      const child = spawn(job.exe, job.args, { cwd: job.cwd, shell: false, windowsHide: true });
      this.child = child;
      const sink = (chunk: string): void => {
        text += chunk;
        job.onOutput(chunk);
      };
      for (const stream of [child.stdout, child.stderr]) {
        // The stream decodes, so a character split between two chunks arrives whole.
        stream.setEncoding("utf8").on("data", sink);
      }
      // After a failed start there may be no `close`; after a normal one there is no `error`.
      child.on("error", (err) => finish(127, err.message));
      child.on("close", (code) => finish(code ?? 1));
    });
  }

  /** Stops the running command, if there is one. Its `run` resolves as cancelled. */
  cancel(): void {
    if (this.child) {
      this.cancelled = true;
      this.child.kill();
    }
  }

  dispose(): void {
    this.disposed = true;
    this.cancel();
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
