const test = require("node:test");
const assert = require("node:assert/strict");
const vm = require("node:vm");
const { readFileSync } = require("node:fs");
const source = readFileSync(require("node:path").join(__dirname, "../ui/js/system.js"), "utf8");
const tick = () => new Promise((resolve) => setImmediate(resolve));

function setup() {
  const requests = [], toasts = [], pop = { hidden: false, items: [], append(...x) { this.items = x; }, set innerHTML(_) { this.items = []; } };
  const ctx = vm.createContext({
    F: () => pop, paint() {}, comfyNote() {}, fmtBytes: String, GB: 1e9, setTimeout() {}, restartComfy() {},
    document: { dispatchEvent() {} }, CustomEvent: class {},
    toast: (text, kind) => toasts.push({ text, kind }),
    el: (tag, props, ...kids) => ({ tag, props, kids }),
    api: (url, opts) => new Promise((resolve, reject) => requests.push({ url, opts, resolve, reject })),
  });
  const cut = (a, b) => source.slice(source.indexOf(a), b ? source.indexOf(b) : undefined);
  vm.runInContext("let sys = { version: '1', online: true };\n" + cut("let pollSeq", "// ComfyUI 沒開起來") +
    cut("function renderPop()") + "\nthis.getSys = () => sys;", ctx);
  const button = () => {
    const find = (n) => n?.tag === "button" && /釋放/.test(n.kids[0]) ? n : (n?.kids || []).map(find).find(Boolean);
    return pop.items.map(find).find(Boolean);
  };
  return { ctx, requests, toasts, button };
}

test("釋放中重畫狀態視窗，按鈕仍停用且不重複送出", async () => {
  const { ctx, requests, toasts, button } = setup();
  ctx.renderPop();
  assert.equal(button().props.disabled, false);
  const run = ctx.freeVram();
  ctx.renderPop();
  assert.equal(button().props.disabled, true);
  assert.equal(button().kids[0], "釋放中…");
  ctx.freeVram();
  assert.equal(requests.length, 1);
  assert.ok(requests[0].opts.timeout > 35000);
  requests[0].resolve({ ok: true, pe_stopped: true, warnings: [] });
  await run;
  assert.equal(button().props.disabled, false);
  assert.equal(toasts[0].kind, "ok");
});

test("部分失敗要說出來；整個失敗後按鈕恢復", async () => {
  const { ctx, requests, toasts, button } = setup();
  let run = ctx.freeVram();
  requests[0].resolve({ ok: true, pe_stopped: true, warnings: ["ComfyUI 逾時"] });
  await run;
  assert.equal(toasts[0].kind, "err");
  assert.match(toasts[0].text, /ComfyUI 逾時/);
  run = ctx.freeVram();
  requests.at(-1).reject(Error("斷線"));
  await run;
  assert.equal(toasts[1].text, "斷線");
  assert.equal(button().props.disabled, false);
});

test("較早送出的狀態查詢晚到，不蓋掉新讀數", async () => {
  const { ctx, requests } = setup();
  ctx.poll(); ctx.poll();
  requests[1].resolve({ version: "new", online: true });
  await tick();
  requests[0].resolve({ version: "old", online: true });
  await tick();
  assert.equal(ctx.getSys().version, "new");
});
