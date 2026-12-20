const test = require("node:test");
const assert = require("node:assert/strict");
const guide = import("../ui/js/film/guide-examples.js");

test("五模式模型稿在每個整秒長度都符合 H3 欄位、圖號與剪接順序", async () => {
  const { examples, modes, modelText } = await guide;
  assert.deepEqual(new Set(examples.map(e => e.mode)), new Set(Object.keys(modes)));
  const audio = ["overall_soundscape", "non_diegetic_music"];
  for (const item of examples) {
    for (let seconds = 5; seconds <= 15; seconds++) {
      const text = modelText(item, seconds);
      assert.ok(Buffer.byteLength(text) < 24000);
      assert.doesNotMatch(text, /undefined|\{cut\}|素材與構圖|逐段拆解/);
      const fields = Array.from(text.matchAll(/^([a-z_]+):/gm), m => m[1]);
      assert.deepEqual(fields, item.mode === "Ref2VA"
        ? ["subject_definitions", "summary", "retention_analysis", "detailed_description", ...audio]
        : ["integrated_multimodal_description", ...audio]);
      if (item.mode === "T2VA") assert.doesNotMatch(text, /Picture \d/);
      if (item.mode === "I2VA") assert.match(text, /^For the target video, .*0\.00 seconds.*<Picture 1>/);
      if (["FL2VA", "L2VA"].includes(item.mode)) {
        const first = text.split("\n")[0];
        assert.ok(first.includes(seconds.toFixed(2) + "-second mark"));
        assert.equal(first.includes("Picture 2"), item.mode === "FL2VA");
      }
      for (const cut of text.matchAll(/At 00:(\d{2}\.\d{3}),/g)) assert.equal(Number(cut[1]), seconds / 2);
    }
  }
  assert.throws(() => modelText(examples[0], 0));
});

test("八篇模型稿經導演台單鏡送拍仍保留結構和圖號", async () => {
  const { examples, modelText, guideFrames } = await guide;
  const { create, draft, fps } = await import("../ui/js/film/project.js");
  const { localRequest } = await import("../ui/js/film/local.js");
  const { telaPlan } = await import("../ui/js/film/recipe.js");
  const a = "h3_a.png", b = "h3_b.png";
  const inputs = { T2VA: {}, I2VA: { first:a }, FL2VA: { first:a,last:b }, L2VA: { last:a }, Ref2VA: { character:a,scene:b } };
  for (const item of examples) {
    const p = create("測試");
    const s = p.shots[0];
    const text = modelText(item, guideFrames(s) / fps);
    Object.assign(s, inputs[item.mode], {prompt:text});
    const params = localRequest(draft(p,0,true), {}, "test", false, s).params;
    assert.ok(params.prompt.endsWith(text));
    assert.deepEqual(params.items.map(x=>x.name), Object.values(inputs[item.mode]));
    s.setup = {engine:"tela"};
    s.length = 124;
    const plan = telaPlan(s,"test",1,s.first,[]);
    assert.equal(plan.prompt,text);
  }
});

test("ComfyUI 依 17n+5 補格，Tela 和動作接續保留成片格數", async () => {
  const { guideFrames, examples, modelText } = await guide;
  assert.deepEqual([120,240,360].map(length => guideFrames({length})), [124,243,362]);
  assert.equal(guideFrames({length:120,motion:true}),120);
  const end = examples.find(e=>e.mode==="L2VA");
  for (let length=39; length<=362; length+=17) {
    const frames=guideFrames({length,setup:{engine:"tela"}});
    assert.equal(frames,length);
    assert.ok(modelText(end,frames/24).includes((length/24).toFixed(2)+"-second mark"));
  }
});
