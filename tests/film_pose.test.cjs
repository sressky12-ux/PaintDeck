const test = require("node:test");
const assert = require("node:assert/strict");
const load = () => import("../ui/js/film/recipe.js");
const at = [0, 170, 323, 459, 612, 782, 952, 1105, 1224, 1449];
const poses = at.map((n, i) => ({ file: "h3_" + (i + 10).toString(16) + "ab.png", at: n }));
const tela = (extra = {}, setup = {}) => ({ prompt: "walk", length: 124, setup: { engine: "tela", ...setup }, ...extra });
const plan = async (s, first = null, motion = []) => (await load()).telaPlan(s, "dry", 1, first, motion);

test("姿勢長鏡：十張釘格、1450 格、無聲與底模送進拍攝單", async () => {
  const s = tela({ prompt: "she turns || she smiles", length: 1450, poses }, { size: "544x960", silent: true, model: "10Eros_Max_8stepTurbo_v1.0_hybrid-int8_HQ.safetensors" });
  const r = await plan(s);
  assert.equal(r.frames, 1450);
  assert.deepEqual(r.pins, at);
  assert.equal(r.refs.length, 10);
  assert.equal(r.silent, true);
  assert.equal(r.checkpoint, s.setup.model);
  assert.equal(r.keep, undefined);
  await assert.rejects(plan({ ...s, poses: [...poses, { file: "h3_ffab.png", at: 1449 }] }), /已經有姿勢圖/);
  await assert.rejects(plan({ ...s, first: "h3_aa.png" }, "h3_aa.png"), /首幀/);
  const shuffled = await plan({ ...s, poses: [poses[1], poses[0]] });
  assert.deepEqual(shuffled.pins, [0, 170], "存放順序不影響送出順序");
});

test("沒動過的設定，拍攝單只有必要欄位", async () => {
  const r = await plan(tela());
  assert.deepEqual(Object.keys(r).sort(), ["budget", "first", "frames", "last", "motion", "prompt", "refs", "seed", "size", "spark", "steps", "ticket"]);
  assert.equal(r.budget, 0, "顯存交給後端看當下餘量");
});

test("任何片長都能拍：往上補到引擎能拍的格數，再裁回指定長度", async () => {
  const { telaFrames } = await load();
  for (const n of [1, 22, 23, 120, 125, 1500, 9999]) {
    const f = telaFrames(n);
    assert.ok(f >= n && f - n < 34 && (f - 5) % 17 === 0, n + " → " + f);
  }
  const r = await plan(tela({ length: 120 }));
  assert.deepEqual([r.frames, r.keep], [124, 120]);
  assert.throws(() => telaFrames(1.5));
});

test("要裁片尾時，尾幀改釘在成片最後一格", async () => {
  const exact = await plan(tela({ last: "h3_ee.png" }));
  assert.equal(exact.last, "h3_ee.png");
  const cut = await plan(tela({ length: 120, last: "h3_ee.png", character: "h3_cc.png", poses: [{ file: "h3_aa.png", at: 40 }] }));
  assert.equal(cut.last, null);
  assert.deepEqual(cut.refs, ["h3_aa.png", "h3_cc.png", "h3_ee.png"]);
  assert.deepEqual(cut.pins, [40, null, 119]);
  await assert.rejects(plan(tela({ length: 120, last: "h3_ee.png", poses: [{ file: "h3_aa.png", at: 119 }] })), /尾幀/);
});

test("姿勢、參考圖、首幀可以混用；關閉的不送", async () => {
  const s = tela({ prompt: "<Picture 2> stays near @人物", character: "h3_cc.png", poses: [{ file: "h3_bb.png", at: null }, { file: "h3_aa.png", at: 60 }, { file: "h3_dd.png", at: 90, off: true }] });
  const r = await plan(s, "h3_ff.png");
  assert.deepEqual(r.refs, ["h3_aa.png", "h3_bb.png", "h3_cc.png"]);
  assert.deepEqual(r.pins, [60, null, null]);
  assert.match(r.prompt, /near <Picture 3>/);
});

test("動作接續也能釘姿勢和尾幀，格號自動扣掉重疊的 22 格", async () => {
  const motion = Array.from({ length: 22 }, (_, i) => "h3_" + i + "a.png");
  const r = await plan(tela({ length: 96, motion: true, last: "h3_ee.png", poses: [{ file: "h3_aa.png", at: 48 }] }), null, motion);
  assert.deepEqual([r.frames, r.keep, r.pins, r.last], [124, 96, [70, 117], null]);
});

test("LoRA 可個別關閉、指定掛法；尺寸、步數、取樣、分窗與自訂參數照填送出", async () => {
  const r = await plan(tela({}, {
    size: "608x1088", steps: 24, budget: 9000,
    loras: [{ name: "a.safetensors", strength: 1.5, mode: "branch" }, { name: "b.safetensors", strength: 1, off: true }, { name: "c.safetensors", strength: -4 }],
    tune: { cfg: 2, negative: "blurry", window: { frames: 243, overlap: 73 }, extra: [{ flag: "--spark-topk", value: "8" }, { flag: "--easycache", value: "0.1", off: true }] },
  }));
  assert.deepEqual([r.size, r.steps, r.budget], ["608x1088", 24, 9000]);
  assert.deepEqual(r.loras, [{ name: "a.safetensors", strength: 1.5, mode: "branch" }, { name: "c.safetensors", strength: -4 }]);
  assert.deepEqual(r.tune, { cfg: 2, negative: "blurry", window: { frames: 243, overlap: 73, blend: "warmup:4:22", rope: "local" }, extra: [["--spark-topk", "8"]] });
  await assert.rejects(plan(tela({}, { tune: { cfg: 2 } })), /負向/);
});

test("寫錯的設定會擋下並說明原因", async () => {
  const { settings } = await load();
  for (const [setup, why] of [
    [{ size: "600x600" }, /32/], [{ steps: 0 }, /1～200/], [{ budget: 500 }, /1000/], [{ model: "../evil.safetensors" }, /底模/],
    [{ loras: [{ name: "a.safetensors", strength: 11 }] }, /-10～10/], [{ tune: { extra: [{ flag: "rm -rf" }] } }, /--/],
    [{ tune: { window: { frames: 90, overlap: 90 } } }, /重疊/],
  ]) assert.throws(() => settings({ setup: { engine: "tela", ...setup } }), why);
});

test("舊的極速、均衡、精修打開後併成同一種拍法", async () => {
  const { settings, storedSetup, telaPlan } = await load();
  const open = (size, accel) => settings({ setup: { v: 2, engine: "tela", size, accel } });
  const fast = open("544x960", { mode: "fast", device: 1, keep: false, spectral: true });
  assert.deepEqual([fast.size, fast.device, fast.warm, fast.tune.spectral, "accel" in fast], ["544x960", 1, false, "on", false]);
  // 均衡和精修原本交片是兩倍大，換成直接拍大
  assert.equal(open("352x608", { mode: "balanced" }).size, "704x1216");
  assert.equal(open("448x800", { mode: "refine" }).size, "704x1280");
  assert.equal(open("1344x768", { mode: "balanced" }).size, "1344x768", "已經夠大的不再放大");
  assert.deepEqual(settings({ setup: storedSetup(fast) }), fast, "存回去再打開結果一樣");
  assert.throws(() => settings({ setup: { engine: "tela", device: -1 } }), /顯卡/);
  assert.equal(settings({ setup: { engine: "tela" } }).size, "960x544", "早期沒寫尺寸的鏡頭不跟著新建議變");
});

test("有釘格的圖就不送 Spectral，勾了仍要開才送", async () => {
  const { telaPlan } = await load();
  const s = (tune, poses) => ({ prompt: "紙船", length: 73, poses, setup: { v: 2, engine: "tela", tune } });
  const poses = [{ file: "h3_a1.png", at: 0 }];
  const plan = (...a) => telaPlan(s(...a), "t", 1, null, []).tune?.spectral;
  assert.equal(plan({ spectral: "on" }), "on");
  assert.equal(plan({ spectral: "on" }, poses), undefined);
  assert.equal(plan({ spectral: "on", spectral_pins: true }, poses), "on");
  const { spectralBlock } = await load();
  const why = (over, tune = {}) => spectralBlock({ ...s({ spectral: "on", ...tune }), ...over });
  assert.equal(why({}), "");
  assert.match(why({ motion: true }, { spectral_pins: true }), /動作接續/, "引擎會拒拍的不能硬開");
  assert.match(why({ length: 500 }), /長片/);
  assert.match(why({}, { sampler: "res_2s" }), /res_2s/);
  // 片尾要裁時尾幀改用釘格送，一樣不開
  assert.equal(telaPlan({ ...s({ spectral: "on" }), length: 72, last: "h3_b.png" }, "t", 1, null, []).tune, undefined);
});

test("缺件清單只算這一鏡真的會用到的", async () => {
  const { requirements }=await import("../ui/js/tela-catalog.js");
  const api=async(path,{json:q})=>{
    assert.equal(path,"/api/film/tela/requirements");
    if(q.checkpoint==="gone.safetensors")throw Error("找不到模型");
    const checkpoint=q.checkpoint||"a.safetensors";
    return {checkpoint,ffmpeg:false,engine:0,missing:[...(checkpoint==="a.safetensors"?[{name:checkpoint,size:10}]:[]),{name:"vae",size:5}]};
  };
  const plan=async selected=>{const {names,bytes}=await requirements(api,selected);return {names,bytes};};
  assert.deepEqual(await plan(""), { names: ["a.safetensors", "vae"], bytes: 15 });
  assert.deepEqual(await plan("b.safetensors"), { names: ["vae"], bytes: 5 });
  assert.deepEqual(await plan("a.safetensors"), { names: ["a.safetensors", "vae"], bytes: 15 });
  await assert.rejects(plan("gone.safetensors"),/找不到模型/);
});

test("舊作品：塞進每鏡的 5500 改為自動，手動預算和舊底模選擇保留", async () => {
  const { settings } = await load();
  assert.equal(settings({ setup: { engine: "tela", budget: 5500 } }).budget, 0);
  assert.equal(settings({ setup: { engine: "tela", budget: 7000 } }).budget, 7000);
  assert.equal(settings({ setup: { v: 2, engine: "tela", budget: 5500 } }).budget, 5500, "新版存的 5500 是使用者自己填的");
  const old = settings({ setup: { engine: "tela", budget: 6000, accel: { mode: "fast", checkpoint: "x.safetensors", manual: true } } });
  assert.deepEqual([old.budget, old.model, "accel" in old], [6000, "x.safetensors", false]);
  assert.equal(settings({ setup: { engine: "tela", budget: 10240, accel: { mode: "fast" } } }).budget, 0);
});
