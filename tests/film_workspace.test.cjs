const test = require("node:test");
const assert = require("node:assert/strict");
const source = () => ({
  character: "h3_01.png",
  scene: "h3_02.png",
  prop: "h3_03.png",
  aliases: { character: "小白", scene: "海邊車站", prop: "紅色行李箱" },
  prompt: "@小白 在 @海邊車站 拿著 @紅色行李箱，@人物 回眸。",
});
test("Comfy 依素材板排序，首尾幀不佔錯參考號碼", async () => {
  const { localRequest } = await import("../ui/js/film/local.js");
  const s = source();
  const body = localRequest(
    { first: "h3_aa.png", segments: [{ last: "h3_bb.png", text: s.prompt, secs: 5 }] },
    {},
    "abc",
    true,
    s,
  );
  assert.match(body.params.prompt, /<Picture 3> 在 <Picture 4> 拿著 <Picture 5>，<Picture 3> 回眸。$/);
  assert.equal(body.params.items[4].name, s.prop);
});
test("同圖只用一個編號，停用時保留設定並拒絕錯誤參考", async () => {
  const { enabledRefs, resolveMentions, checkRefs, inheritRefs } = await import("../ui/js/film/continuity.js");
  const s = source();
  s.prop = s.scene;
  assert.equal(resolveMentions("@場景 @紅色行李箱", s, enabledRefs(s)), "<Picture 2> <Picture 2>");
  assert.deepEqual(s.aliases, inheritRefs(s).aliases);
  s.propOff = true;
  assert.throws(() => resolveMentions(s.prompt, s, enabledRefs(s)), /紅色行李箱/);
  for (const bad of ["人物", "小白", "a.*", "甲 乙"])
    assert.throws(() => checkRefs({ ...s, aliases: { ...s.aliases, scene: bad } }));
});
test("Tela 依 refs 排序，場記與提示詞原稿保留，名稱長短重疊優先最長", async () => {
  const { telaPlan, snapshotRecipe } = await import("../ui/js/film/recipe.js");
  const s = { ...source(), length: 124, setup: { engine: "tela" }, propOff: true, prompt: "@小白站 @小白" };
  s.aliases.scene = "小白站";
  const plan = telaPlan(s, "x", 1, "h3_ab.png", []);
  assert.equal(plan.prompt, "<Picture 2> <Picture 1>");
  assert.deepEqual(snapshotRecipe(s, plan, null).shot.aliases, s.aliases);
  assert.equal(s.prompt, "@小白站 @小白");
});
