import assert from "node:assert/strict";
import test from "node:test";
import { createHttpVmLanes, httpVmCount, httpVmRoutes } from "../dist/http-vms.js";

test("the primary is the only guest by default, including selected reads and background", async () => {
  assert.equal(httpVmCount(), 1);
  for (const bad of [2, "0", "3", "02", {}, null]) assert.throws(() => httpVmCount(bad), RangeError);
  let booted = 0;
  const lanes = createHttpVmLanes(async (primary) => ({ primary, boot: ++booted }), 1);
  const guests = await Promise.all([lanes.primary((x) => x), lanes.http((x) => x), lanes.background((x) => x)]);
  assert.ok(guests.every((x) => x === guests[0] && x.primary));
  assert.equal(booted, 1);
});

test("an explicitly selected read has a lazy independent guest while the primary is busy", async () => {
  let release, started;
  const hold = new Promise((r) => { release = r; });
  const ready = new Promise((r) => { started = r; });
  const boots = [];
  const lanes = createHttpVmLanes(async (primary) => { boots.push(primary); return { primary, state: [] }; }, 2);
  assert.deepEqual(boots, []);
  const slow = lanes.primary(async (vm) => {
    vm.state.push("slow");
    started();
    await hold;
    assert.deepEqual(vm.state, ["slow"]);
  });
  await ready;
  const requests = Array.from({ length: 5 }, () => lanes.http((x) => x));
  const guests = await Promise.all(requests);
  assert.ok(guests.every((x) => x === guests[0] && !x.primary));
  assert.deepEqual(guests[0].state, []);
  assert.deepEqual(boots, [true, false]);
  release();
  await slow;
  assert.equal(await lanes.background((vm) => vm.primary), true);
});

test("aborted requests do not dispatch and an unsuccessful read boot can retry", async () => {
  let boots = 0;
  const lanes = createHttpVmLanes(async () => {
    if (++boots === 1) throw Error("boot failed");
    return boots;
  }, 2);
  const aborted = new AbortController();
  aborted.abort();
  await assert.rejects(lanes.http(() => assert.fail("dispatched"), aborted.signal), { name: "AbortError" });
  await assert.rejects(lanes.http(() => assert.fail("dispatched")), /boot failed/);
  assert.equal(await lanes.http((id) => id), 2);
});

test("a read guest requires explicit exact GET or HEAD paths", () => {
  assert.deepEqual([...httpVmRoutes("GET /posts,HEAD /health", 2)], ["GET /posts", "HEAD /health"]);
  assert.deepEqual([...httpVmRoutes(undefined, 1)], []);
  for (const raw of [undefined, " ", "POST /posts", "GET /posts?limit=5", "GET /posts#foo"]) {
    assert.throws(() => httpVmRoutes(raw, 2), RangeError);
  }
});
