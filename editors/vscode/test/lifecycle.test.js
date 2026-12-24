// Unit tests for the order and the time limit of starting and stopping the language server.
const test = require("node:test");
const assert = require("node:assert");
const { Queue, within } = require("../out/lifecycle.js");

const wait = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

test("steps run one after the other, also after one that failed", async () => {
  const queue = new Queue();
  const done = [];
  const slow = queue.run(async () => {
    await wait(20);
    done.push("slow");
  });
  const failing = queue.run(async () => {
    done.push("failing");
    throw new Error("no server");
  });
  const last = queue.run(async () => done.push("last"));
  await slow;
  await assert.rejects(failing, /no server/);
  await last;
  assert.deepStrictEqual(done, ["slow", "failing", "last"]);
});

test("work that never ends is given up, and other work keeps its outcome", async () => {
  await assert.rejects(within(new Promise(() => {}), 20), /no answer after 0.02 seconds/);
  assert.strictEqual(await within(wait(1).then(() => "ready"), 1000), "ready");
  await assert.rejects(within(Promise.reject(new Error("refused")), 1000), /refused/);
});
