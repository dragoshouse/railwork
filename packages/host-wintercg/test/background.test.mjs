import assert from "node:assert/strict";
import test from "node:test";
import { consumeQueue, queueProducer, workerQueueOptions } from "../dist/background.js";

test("declared aliases route only to their named bindings and preserve default", async () => {
  const delivered = [];
  const target = (name) => ({ send: async (message) => delivered.push([name, message]) });
  const { queues } = workerQueueOptions({
    RAILWORK_QUEUES: "imports=INBOUND, digests=MAIL",
    INBOUND: target("imports"), MAIL: target("digests"), RAILWORK_QUEUE: target("default"),
  });
  const pending = [];
  const send = queueProducer({ queues }, pending);
  assert.deepEqual(await Promise.all([send("digests", "A"), send("imports", "B"), send("default", "C")]), [0, 0, 0]);
  assert.deepEqual(delivered, [["digests", "A"], ["imports", "B"], ["default", "C"]]);
  assert.equal(await send("unknown", "D"), -1);
  assert.equal(await send("constructor", "E"), -1);
  assert.deepEqual(pending, []);
  assert.throws(() => workerQueueOptions({ RAILWORK_QUEUES: "required=ABSENT" }), /Missing required Railwork queue binding/);
  assert.throws(() => workerQueueOptions({ RAILWORK_QUEUES: "bad" }), /alias=BINDING/);
  assert.throws(() => workerQueueOptions({ RAILWORK_QUEUES: "imports=MAIL,imports=MAIL", MAIL: target("x") }), /Duplicate/);
});

test("memory is opt-in by name, and send failures are not retried or buffered", async () => {
  const pending = [];
  let attempts = 0;
  const send = queueProducer({ queues: { broken: { async send() { attempts++; throw Error("provider failure"); } } }, localQueueBindings: ["test", "broken"] }, pending);
  assert.equal(await send("test", "A"), 0);
  assert.equal(await send("missing", "B"), -1);
  assert.equal(await send("broken", "C"), -1);
  assert.equal(attempts, 1);
  assert.deepEqual(pending, [{ queue: "test", payload: "A" }]);
  pending.length = 1024;
  assert.equal(await send("test", "full"), -1);
});

test("consumer settles each message independently", async () => {
  const outcome = [];
  const messages = [1, 2, 3].map((body) => ({ body, ack: () => outcome.push([body, "ack"]), retry: () => outcome.push([body, "retry"]) }));
  await consumeQueue({ messages }, async (body) => { if (body === 2) throw Error("failed"); return body === 1; });
  assert.deepEqual(outcome, [[1, "ack"], [2, "retry"], [3, "retry"]]);
});
