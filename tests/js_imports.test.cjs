// 靜態守門：驗證繪匣導演工作台新拆模組的 ESM 語法、named import↔export 完整性、零死 import 與零裸狀態外洩
const test = require("node:test");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const { spawnSync } = require("node:child_process");

const ROOT = path.resolve(__dirname, "..");
const FILM_DIR = path.join(ROOT, "ui", "js", "film");

const SPLIT_FILES = [
  "main.js",
  "shoot.js",
  "track-view.js",
  "track-math.js",
  "track-media.js",
];

function stripCommentsAndStrings(src) {
  return src
    .replace(/\/\/[^\n]*/g, "")
    .replace(/\/\*[\s\S]*?\*\//g, "")
    .replace(/"(?:\\.|[^"\\\n])*"|'(?:\\.|[^'\\\n])*'/g, '""');
}

function parseImports(src) {
  const out = [];
  const re = /^import\s+(?:\*\s+as\s+(\w+)|\{([^}]+)\})\s+from\s+["']([^"']+)["'];?/gm;
  for (const m of src.matchAll(re)) {
    out.push({ start: m.index, end: m.index + m[0].length, ns: m[1], names: m[2], rel: m[3] });
  }
  return out;
}

test("導演工作台拆分模組皆通過 node --check ESM 語法驗證", () => {
  for (const name of SPLIT_FILES) {
    const fp = path.join(FILM_DIR, name);
    const src = fs.readFileSync(fp, "utf8");
    const r = spawnSync(process.execPath, ["--check", "--input-type=module"], {
      input: src,
      encoding: "utf8",
    });
    assert.equal(r.status, 0, `film/${name} 語法錯誤：${r.stderr}`);
  }
});

test("導演工作台拆分模組所有 named import 對應真實 export 且零未使用殘留", () => {
  for (const name of SPLIT_FILES) {
    const fp = path.join(FILM_DIR, name);
    const src = fs.readFileSync(fp, "utf8");
    const imports = parseImports(src);
    let body = src;
    for (let i = imports.length - 1; i >= 0; i--) {
      body = body.slice(0, imports[i].start) + body.slice(imports[i].end);
    }
    const cleanBody = stripCommentsAndStrings(body);

    for (const imp of imports) {
      const target = path.resolve(path.dirname(fp), imp.rel);
      assert.ok(fs.existsSync(target), `film/${name} 找不到匯入目標 ${imp.rel}`);
      const targetSrc = fs.readFileSync(target, "utf8");
      if (imp.ns) {
        assert.ok(
          new RegExp(`(?<![.\\w$])${imp.ns}\\b`).test(cleanBody),
          `film/${name} 未使用的 namespace import：${imp.ns}`,
        );
        continue;
      }
      for (const raw of imp.names.split(",")) {
        const item = raw.trim();
        if (!item) continue;
        const [orig, local] = item.includes(" as ")
          ? item.split(" as ").map((s) => s.trim())
          : [item, item];
        const escOrig = orig.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
        const escLocal = local.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
        const hasExport =
          new RegExp(`\\bexport\\s+(?:async\\s+)?(?:function|const|let|var|class)\\s+${escOrig}(?![\\w$])`).test(targetSrc) ||
          new RegExp(`\\bexport\\s*\\{[^}]*(?<![\\w$])${escOrig}(?![\\w$])`).test(targetSrc);
        assert.ok(hasExport, `film/${name} 匯入的 ${orig} 不存在於 ${imp.rel}`);
        const used = new RegExp(`(?<![.\\w$])${escLocal}(?![\\w$])`).test(cleanBody);
        assert.ok(used, `film/${name} 殘留未使用的 import：${local}`);
      }
    }
  }
});

test("film/shoot.js 與 film/main.js 的 ctx 鍵完全一致且不裸用父檔可變狀態", () => {
  const mainSrc = fs.readFileSync(path.join(FILM_DIR, "main.js"), "utf8");
  const shootSrc = fs.readFileSync(path.join(FILM_DIR, "shoot.js"), "utf8");

  const destr = shootSrc.match(/const\s*\{([^}]+)\}\s*=\s*ctx;/);
  assert.ok(destr, "shoot.js 找不到 ctx 解構");
  const needed = new Set(destr[1].match(/[A-Za-z_$][\w$]*/g) || []);
  for (const m of shootSrc.matchAll(/\bctx\.([A-Za-z_$][\w$]*)/g)) needed.add(m[1]);

  const callMatch = mainSrc.match(/createFilmShoot\(\{([\s\S]*?)\}\);/);
  assert.ok(callMatch, "main.js 找不到 createFilmShoot({...})");
  const passedBody = callMatch[1].replace(/\{[^{}]*\}/g, "{}");
  const passed = new Set();
  for (const line of passedBody.split(/\r?\n/)) {
    const k = line.trim().replace(/,$/, "").split(":")[0].trim();
    if (/^[A-Za-z_$][\w$]*$/.test(k)) passed.add(k);
  }

  for (const k of needed) assert.ok(passed.has(k), `main.js 漏傳 ctx.${k} 給 shoot.js`);
  for (const k of passed) assert.ok(needed.has(k), `main.js 多傳未使用的 ctx.${k} 給 shoot.js`);

  const clean = stripCommentsAndStrings(shootSrc);
  const forbidden = ["project", "focusIndex", "generation", "queue", "dirty", "uid", "editing", "mixing", "frame"];
  for (const [idx, line] of clean.split(/\r?\n/).entries()) {
    for (const sym of forbidden) {
      const re = new RegExp(`(?<![.\\w$])${sym}\\b(?!\\s*:)`, "g");
      if (re.test(line)) {
        assert.fail(`film/shoot.js:${idx + 1} 裸用父檔狀態 ${sym}：${line.trim()}`);
      }
    }
  }
});
