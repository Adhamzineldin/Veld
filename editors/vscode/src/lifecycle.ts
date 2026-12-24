// How the language server is started and stopped: one step after the other, and none for ever.
// No `vscode` import (see test/lifecycle.test.js).

/** Runs steps in the order they are asked for. One that fails does not keep the next from running. */
export class Queue {
  private last: Promise<unknown> = Promise.resolve();

  run<T>(step: () => Promise<T>): Promise<T> {
    const result = this.last.then(step);
    this.last = result.catch(() => undefined);
    return result;
  }
}

/** The outcome of `work`, or an error when there is none after `ms` milliseconds. */
export async function within<T>(work: Promise<T>, ms: number): Promise<T> {
  let timer: NodeJS.Timeout | undefined;
  const late = new Promise<never>((_, reject) => {
    timer = setTimeout(() => reject(new Error(`no answer after ${ms / 1000} seconds`)), ms);
  });
  try {
    return await Promise.race([work, late]);
  } finally {
    clearTimeout(timer);
  }
}
