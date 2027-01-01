const test = require("node:test");
const assert = require("node:assert/strict");
const path = require("node:path");
const { pathToFileURL } = require("node:url");
const { execFileSync } = require("node:child_process");

const ROOT = path.resolve(__dirname, "..");

async function loadMod(relPath) {
  return import(pathToFileURL(path.join(ROOT, relPath)).href);
}

test("imgmeta.js: missingLoras、resolveInstalledLora、assetKey、preferredHubSource 與 matchBadgeText 正確判斷缺漏、改名與同名候選", async () => {
  const { missingLoras, resolveInstalledLora, preferredHubSource, matchBadgeText, stem, findIn, assetKey, mountMissingAssets } = await loadMod("ui/js/imgmeta.js");
  assert.equal(typeof mountMissingAssets, "function");
  assert.equal(matchBadgeText({ exact: true, match_kind: "exact_file" }), "✓ 精確命中");
  assert.equal(matchBadgeText({ exact: false, match_kind: "ambiguous_file" }), "同名候選（請確認）");
  assert.equal(matchBadgeText({ exact: false, match_kind: "keyword" }), "相似候選");
  assert.equal(assetKey("model", "moss_image_sft.safetensors"), "model:moss_image_sft");
  assert.equal(assetKey("lora", "moss_image_sft.safetensors"), "lora:moss_image_sft");
  assert.equal(stem("moss/优化_暖阳辉光_Afterlight.safetensors"), "优化_暖阳辉光_afterlight");
  assert.equal(findIn(["moss/Afterlight.safetensors"], "afterlight"), "moss/Afterlight.safetensors");
  // 原圖裡是改過中文名的檔名，下載 C 站原檔後仍能自動對應到本地檔
  assert.equal(
    resolveInstalledLora(
      ["moss/Moss-Afterlight-V1.safetensors"],
      "优化_暖阳辉光_Afterlight.safetensors",
      "Moss-Afterlight-V1.safetensors"
    ),
    "moss/Moss-Afterlight-V1.safetensors"
  );

  const params = {
    loras: [
      { name: "加速_16步高画质_cfg1.safetensors", strength: 1 },
      { name: "画风_MJ中式美学_触发词MJCN_Style.safetensors", strength: 0.8 },
      { name: "my_installed_style.safetensors", strength: 0.5 },
    ],
  };
  const miss = missingLoras(params, ["anima/my_installed_style.safetensors"]);
  assert.deepEqual(
    miss.map((x) => x.name),
    ["加速_16步高画质_cfg1.safetensors", "画风_MJ中式美学_触发词MJCN_Style.safetensors"]
  );
  const doneMap = new Map([
    [assetKey("lora", "画风_MJ中式美学_触发词MJCN_Style.safetensors"), { status: "done", fileName: "moss base heal_000006000.safetensors" }],
  ]);
  assert.deepEqual(
    missingLoras(params, ["anima/my_installed_style.safetensors"], doneMap).map((x) => x.name),
    ["加速_16步高画质_cfg1.safetensors"]
  );

  assert.equal(preferredHubSource("优化_暖阳辉光_Afterlight.safetensors"), "modelscope");
  assert.equal(preferredHubSource("cinematic_lighting_v2.safetensors"), "civitai");
});

test("imgmeta.js、models.js 與 hub.js 通過語法檢查", () => {
  for (const rel of ["ui/js/imgmeta.js", "ui/js/models.js", "ui/js/hub.js"]) {
    execFileSync(process.execPath, ["--check", path.join(ROOT, rel)], { stdio: "pipe" });
  }
});
