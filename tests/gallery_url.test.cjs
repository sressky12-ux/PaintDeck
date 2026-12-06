const test = require("node:test");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const { pathToFileURL } = require("node:url");

const ROOT = path.resolve(__dirname, "..");

async function loadUtil() {
  return import(pathToFileURL(path.join(ROOT, "ui", "js", "util.js")).href);
}

test("galleryImgUrl / galleryThumbUrl 無 meta 時維持裸路徑，有 meta 時帶上世代參數", async () => {
  const prevDoc = globalThis.document;
  try {
    let metaEpoch = null;
    globalThis.document = {
      querySelector(sel) {
        if (sel === 'meta[name="anima-db-epoch"]' && metaEpoch !== null) return { content: metaEpoch };
        return null;
      },
      addEventListener() {},
    };
    const { galleryImgUrl, galleryThumbUrl } = await loadUtil();
    assert.equal(galleryImgUrl(42), "/img/42");
    assert.equal(galleryThumbUrl(42), "/thumb/42");

    metaEpoch = "a1b2c3d4";
    assert.equal(galleryImgUrl(42), "/img/42?v=a1b2c3d4");
    assert.equal(galleryThumbUrl(42), "/thumb/42?v=a1b2c3d4");
  } finally {
    if (prevDoc === undefined) delete globalThis.document;
    else globalThis.document = prevDoc;
  }
});

test("前端 JS 不再直接拼裸 /img/${...} 或 /thumb/${...}（統一透過 util.js）", () => {
  const jsDir = path.join(ROOT, "ui", "js");
  const bad = [];
  for (const name of fs.readdirSync(jsDir)) {
    if (!name.endsWith(".js") || name === "util.js") continue;
    const src = fs.readFileSync(path.join(jsDir, name), "utf8");
    const lines = src.split(/\r?\n/);
    lines.forEach((line, idx) => {
      if (/`\/(?:img|thumb)\/\$\{/.test(line)) {
        bad.push(`${name}:${idx + 1}: ${line.trim()}`);
      }
    });
  }
  assert.deepEqual(bad, [], `發現未走 galleryImgUrl/galleryThumbUrl 的直接拼接：\n${bad.join("\n")}`);
});
