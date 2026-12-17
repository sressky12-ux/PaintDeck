const test = require("node:test");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const { pathToFileURL } = require("node:url");
const { execFileSync } = require("node:child_process");

const ROOT = path.resolve(__dirname, "..");

async function loadMod(relPath) {
  return import(pathToFileURL(path.join(ROOT, relPath)).href);
}

test("grid.js: dateGroupLabel 依本地日期回傳今天／昨天／YYYY-MM-DD", async () => {
  const { dateGroupLabel } = await loadMod("ui/js/gallery/grid.js");
  const now = new Date(2026, 11, 17, 15, 30, 0).getTime();
  const todayTs = Math.floor(new Date(2026, 11, 17, 9, 0, 0).getTime() / 1000);
  const yestTs = Math.floor(new Date(2026, 11, 16, 22, 15, 0).getTime() / 1000);
  const oldTs = Math.floor(new Date(2026, 10, 5, 8, 0, 0).getTime() / 1000);

  assert.equal(dateGroupLabel(todayTs, now), "今天");
  assert.equal(dateGroupLabel(yestTs, now), "昨天");
  assert.equal(dateGroupLabel(oldTs, now), "2026-11-05");
  assert.equal(dateGroupLabel(null, now), "未知日期");
});

test("grid.js: tileAspectRatio 計算並 clamp 在 [0.55, 2.1]，缺寬高回 0.85", async () => {
  const { tileAspectRatio } = await loadMod("ui/js/gallery/grid.js");
  assert.equal(tileAspectRatio({ width: 1000, height: 1000 }), 1);
  assert.equal(tileAspectRatio({ width: 100, height: 500 }), 0.55);
  assert.equal(tileAspectRatio({ width: 3000, height: 500 }), 2.1);
  assert.equal(tileAspectRatio({ width: 0, height: 500 }), 0.85);
  assert.equal(tileAspectRatio({}), 0.85);
});

test("grid.js: groupItemsByDateAndBatch 折疊同天同批、展開散開、跨天不亂併", async () => {
  const { groupItemsByDateAndBatch } = await loadMod("ui/js/gallery/grid.js");
  const now = new Date(2026, 11, 17, 18, 0, 0).getTime();
  const t1 = Math.floor(new Date(2026, 11, 17, 12, 0, 0).getTime() / 1000);
  const t2 = Math.floor(new Date(2026, 11, 17, 11, 59, 0).getTime() / 1000);
  const y1 = Math.floor(new Date(2026, 11, 16, 23, 50, 0).getTime() / 1000);

  const items = [
    { id: 10, created: t1, batch_id: "b_1" },
    { id: 11, created: t2, batch_id: "b_1" },
    { id: 12, created: t2, batch_id: null },
    // 與前面同 batch_id 但跨天，不應併入今天
    { id: 13, created: y1, batch_id: "b_1" },
  ];

  const collapsed = groupItemsByDateAndBatch(items, { stackOn: true, expandedBatches: new Set(), nowMs: now });
  assert.equal(collapsed.length, 2);
  assert.equal(collapsed[0].label, "今天");
  assert.equal(collapsed[0].count, 3);
  assert.equal(collapsed[0].entries.length, 2);
  assert.equal(collapsed[0].entries[0].kind, "stack");
  assert.equal(collapsed[0].entries[0].batchId, "b_1");
  assert.deepEqual(collapsed[0].entries[0].members.map((x) => x.id), [10, 11]);
  assert.equal(collapsed[0].entries[1].kind, "item");
  assert.equal(collapsed[0].entries[1].rec.id, 12);

  assert.equal(collapsed[1].label, "昨天");
  assert.equal(collapsed[1].entries.length, 1);
  assert.equal(collapsed[1].entries[0].kind, "item");
  assert.equal(collapsed[1].entries[0].rec.id, 13);

  // 展開後應散開
  const expanded = groupItemsByDateAndBatch(items, { stackOn: true, expandedBatches: new Set(["b_1"]), nowMs: now });
  assert.equal(expanded[0].entries.length, 3);
  assert.ok(expanded[0].entries.every((e) => e.kind === "item"));

  // 關閉抽卡堆時全部散開
  const off = groupItemsByDateAndBatch(items, { stackOn: false, expandedBatches: new Set(), nowMs: now });
  assert.equal(off[0].entries.length, 3);
  assert.ok(off[0].entries.every((e) => e.kind === "item"));
});

test("grid.js: formatTrashSummary 正確處理混合跳過、全收藏跳過與失敗情境", async () => {
  const { formatTrashSummary } = await loadMod("ui/js/gallery/grid.js");

  const mixed = formatTrashSummary({ count: 3, skipped: 2, failed: [] }, "移到回收區");
  assert.equal(mixed.level, "ok");
  assert.match(mixed.text, /3/);
  assert.match(mixed.text, /跳過 2/);

  const allFav = formatTrashSummary({ count: 0, skipped: 4, failed: [] }, "移到回收區");
  assert.equal(allFav.level, "ok");
  assert.match(allFav.text, /全部 4/);
  assert.match(allFav.text, /收藏鎖定/);

  const failed = formatTrashSummary({ count: 1, skipped: 0, failed: [9], error: "磁碟忙線" }, "移到回收區");
  assert.equal(failed.level, "err");
  assert.match(failed.text, /1 張無法/);
  assert.match(failed.text, /磁碟忙線/);
});

test("cull.js: handleCullKey 鍵盤狀態轉換與 fav=1 不可標待刪保護", async () => {
  const { handleCullKey } = await loadMod("ui/js/gallery/cull.js");
  const calls = [];
  const handlers = {
    onStep: (d) => calls.push(["step", d]),
    onToggleFav: (rec) => calls.push(["fav", rec.id]),
    onToggleReject: (rec, opts) => calls.push(["rej", rec.id, opts.autoAdvance]),
    onLockedReject: (rec) => calls.push(["locked", rec.id]),
    onOpenLightbox: (rec, idx) => calls.push(["lb", rec.id, idx]),
  };
  const items = [
    { id: 1, fav: 0, flag: 0 },
    { id: 2, fav: 1, flag: 0 },
  ];

  let prevented = 0;
  const ev = (key) => ({ key, preventDefault: () => { prevented++; } });

  assert.equal(handleCullKey(ev("ArrowRight"), { items, activeId: 1, view: "all" }, handlers), true);
  assert.equal(handleCullKey(ev("ArrowLeft"), { items, activeId: 1, view: "all" }, handlers), true);
  assert.equal(handleCullKey(ev("f"), { items, activeId: 1, view: "all" }, handlers), true);
  assert.equal(handleCullKey(ev("x"), { items, activeId: 1, view: "all" }, handlers), true);
  assert.equal(handleCullKey(ev(" "), { items, activeId: 1, view: "all" }, handlers), true);
  // fav=1 按 X 必須走 onLockedReject，不可走 onToggleReject
  assert.equal(handleCullKey(ev("x"), { items, activeId: 2, view: "all" }, handlers), true);

  assert.deepEqual(calls, [
    ["step", 1],
    ["step", -1],
    ["fav", 1],
    ["rej", 1, true],
    ["lb", 1, 0],
    ["locked", 2],
  ]);
  assert.equal(prevented, 6);
});

test("ui/index.html 必備新元素 ID 存在，且 ui/css/app.css 的 .gallery 已移除 columns", () => {
  const html = fs.readFileSync(path.join(ROOT, "ui", "index.html"), "utf8");
  const requiredIds = [
    "galFavN",
    "galUnfavN",
    "galRejN",
    "galViewMode",
    "galStackToggle",
    "galUndoBar",
    "galRejBar",
    "selInvert",
    "galSurveyModal",
    "galCullStage",
  ];
  for (const id of requiredIds) {
    assert.ok(html.includes(`id="${id}"`), `ui/index.html 缺少 id="${id}"`);
  }

  const css = fs.readFileSync(path.join(ROOT, "ui", "css", "app.css"), "utf8");
  const galleryRules = css.match(/\.gallery(?:\.small)?\s*\{[^}]*\}/g) || [];
  assert.ok(galleryRules.length > 0, "ui/css/app.css 找不到 .gallery 樣式");
  for (const rule of galleryRules) {
    assert.ok(!/(?<![a-z-])columns\s*:/.test(rule), `ui/css/app.css 的 .gallery 規則不應保留 columns: -> ${rule}`);
  }
});

test("所有新增與修改的圖庫／生成 JS 皆通過 node --check 語法驗證，且無裸路徑拼接", () => {
  const files = [
    "ui/js/gallery.js",
    "ui/js/gallery/grid.js",
    "ui/js/gallery/cull.js",
    "ui/js/gallery/survey.js",
    "ui/js/gallery/sidebar.js",
    "ui/js/gallery/inspector.js",
    "ui/js/gen.js",
  ];
  for (const rel of files) {
    const abs = path.join(ROOT, rel);
    execFileSync(process.execPath, ["--check", abs], { stdio: "pipe" });
    const src = fs.readFileSync(abs, "utf8");
    assert.ok(!/`\/(?:img|thumb)\/\$\{/.test(src), `${rel} 不應直接拼裸 /img/ 或 /thumb/`);
  }
});

test("sidebar.js: buildCleanPayload 支援四種 scope、天數 clamp 與 dry_run 預設", async () => {
  const { buildCleanPayload } = await loadMod("ui/js/gallery/sidebar.js");

  assert.deepEqual(buildCleanPayload("all_unfav"), { scope: "all_unfav", dry_run: true });
  assert.deepEqual(buildCleanPayload("unclassified_unfav", 30, false), { scope: "unclassified_unfav", dry_run: false });
  assert.deepEqual(buildCleanPayload("rejected", 7, true), { scope: "rejected", dry_run: true });

  assert.deepEqual(buildCleanPayload("older_than_days", 14, true), { scope: "older_than_days", dry_run: true, days: 14 });
  assert.deepEqual(buildCleanPayload("older_than_days", "", true), { scope: "older_than_days", dry_run: true, days: 7 });
  assert.deepEqual(buildCleanPayload("older_than_days", 0, false), { scope: "older_than_days", dry_run: false, days: 1 });
  assert.deepEqual(buildCleanPayload("older_than_days", 99999, true), { scope: "older_than_days", dry_run: true, days: 3650 });

  assert.deepEqual(buildCleanPayload("unknown_scope", 7, false), { scope: "all_unfav", dry_run: false });
});

test("inspector.js: draftIdsForTrim 正確挑出非終版未收藏草稿，排除終版、收藏、已待刪與已回收", async () => {
  const { draftIdsForTrim } = await loadMod("ui/js/gallery/inspector.js");

  assert.deepEqual(draftIdsForTrim([]), []);
  assert.deepEqual(draftIdsForTrim([{ id: 10, fav: 0, flag: 0, deleted: 0 }]), []);

  const chain = [
    { id: 101, fav: 0, flag: 0, deleted: 0 }, // 草稿，應標待刪
    { id: 102, fav: 1, flag: 0, deleted: 0 }, // 已收藏，排除
    { id: 103, fav: 0, flag: 1, deleted: 0 }, // 已待刪，排除
    { id: 104, fav: 0, flag: 0, deleted: 1 }, // 已回收，排除
    { id: 105, fav: 0, flag: 0, deleted: 0 }, // 草稿，應標待刪
    { id: 106, fav: 0, flag: 0, deleted: 0 }, // 終版（最後一筆），永遠排除
  ];
  assert.deepEqual(draftIdsForTrim(chain), [101, 105]);
});

test("ui/index.html 必備 Phase 3 三欄工作台與清倉精靈元素 ID 存在", () => {
  const html = fs.readFileSync(path.join(ROOT, "ui", "index.html"), "utf8");
  const requiredPhase3Ids = [
    "galDesk",
    "galSidebar",
    "galInspector",
    "galSideToggle",
    "galInsToggle",
    "galSideAlbums",
    "galSideAlbumNew",
    "galCleanOpen",
    "galCleanModal",
    "galCleanScope",
    "galCleanDaysWrap",
    "galCleanDays",
    "galCleanPreview",
    "galCleanRun",
    "galAllN",
    "galUnclsN",
  ];
  for (const id of requiredPhase3Ids) {
    assert.ok(html.includes(`id="${id}"`), `ui/index.html 缺少 Phase 3 元素 id="${id}"`);
  }
});
