const { test } = require("node:test");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const vm = require("node:vm");

function queue(api) {
  const messages = [], buttons = ["x", "x", "y"].map(jobAction => ({ dataset: { jobAction }, disabled: false }));
  const src = fs.readFileSync(path.join(__dirname, "../ui/js/queue.js"), "utf8");
  const ctx = { api, toast: msg => messages.push(msg), refresh() {}, document: { querySelectorAll: () => buttons },
    el: (_, attrs) => attrs, STATUS: { done: "完成" } };
  vm.runInNewContext(src.slice(src.indexOf("const busyJobs"), src.indexOf("async function reuse")).replaceAll("export ", ""), ctx);
  return { ...ctx, buttons, messages };
}

test("short errors stay readable and expanded details retain every line", () => {
  const src = fs.readFileSync(path.join(__dirname, "../ui/js/queue.js"), "utf8");
  const ctx = { el: (tag, attrs, ...children) => ({ tag, children }) };
  vm.runInNewContext(src.slice(src.indexOf("function errorDetails"), src.indexOf("function timeText")), ctx);
  assert.equal(ctx.errorDetails("找不到模型").tag, "div");
  const text = "節點離線\n" + "abc".repeat(200);
  const details = ctx.errorDetails(text);
  assert.equal(details.tag, "details");
  assert.equal(details.children[0].tag, "summary");
  assert.equal(details.children[1].children[0], text);
});

test("parallel node time uses the slowest queue, filters keep failures separate", () => {
  const src = fs.readFileSync(path.join(__dirname, "../ui/js/queue.js"), "utf8");
  const ctx = { etaOf: j => ({ left: j.left }), fmtSecs: String, avgFallback: null };
  vm.runInNewContext(src.slice(src.indexOf("function taskSummary"), src.indexOf("function render()")), ctx);
  const list = [
    { status: "running", left: 10 }, { status: "running", left: 15, params: { _node: "gpu1" } },
    { status: "queued", avg_seconds: 9 }, { status: "error" }, { status: "lost" }, { status: "cancelled" },
  ];
  assert.equal(ctx.taskSummary(list).text, "執行中 2・排隊 1・全部畫完約 19");
  assert.deepEqual(ctx.filterJobs(list, "failed"), list.slice(3, 5));
  assert.deepEqual(ctx.filterJobs(list, "active"), list.slice(0, 3));
  list[2].avg_seconds = null;
  assert.equal(ctx.taskSummary(list).text, "執行中 2・排隊 1");
});

test("retry locks both task views and releases them on network failure", async () => {
  let calls = 0;
  const q = queue(async () => { calls++; throw Error("離線"); });
  const job = { id: "x" };
  const first = q.retry(job, false);
  const second = q.retry(job, true);
  assert.deepEqual(q.buttons.map(b => b.disabled), [true, true, false]);
  assert.equal(q.actionButton(job).disabled, true);
  await Promise.all([first, second]);
  assert.equal(calls, 1);
  assert.equal(q.buttons.every(b => !b.disabled), true);
  await q.retry(job, false);
  assert.equal(calls, 2);
});

test("cancel distinguishes acknowledgement, completion, and confirmed cancellation", async () => {
  const states = ["cancelling", "done", "cancelled"];
  const q = queue(async (url, opts) => {
    assert.equal(url, "/api/cancel");
    assert.equal(opts.json.job, "x");
    return { status: states.shift() };
  });
  for (let i = 0; i < 3; i++) await q.cancel({ id: "x" });
  assert.deepEqual(q.messages, ["已送出停止要求，等待節點回報", "任務狀態已更新：完成", "已取消"]);
});
