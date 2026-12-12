const { test } = require("node:test");
const assert = require("node:assert/strict");
const http = require("node:http");

test("Danbooru MCP keeps local tags offline and exposes only read-only gallery operations", async t => {
  const seen = [];
  let loaded = false, error = false;
  const server = http.createServer((req, res) => {
    const u = new URL(req.url, "http://localhost");
    seen.push([req.method, u]);
    const reply = data => res.end(JSON.stringify(data));
    if (u.pathname === "/api/tags") return reply([{ tag: "blue sky" }]);
    if (u.pathname === "/api/booru/status") return reply({ online: true, installed: true, loaded });
    if (error) { res.statusCode = 502; return reply({ message: "HTTP 403 private-test-marker" }); }
    if (u.pathname.endsWith("/detail")) return reply({ postId: "9", tags: { general: ["blue_sky"] } });
    if (u.pathname.endsWith("/search")) return reply({ posts: [{ postId: "9", extra: "hidden" }, { postId: "10" }] });
    res.writeHead(404); res.end();
  });
  await new Promise(resolve => server.listen(0, "127.0.0.1", resolve));
  const prev = process.env.ANIMA_URL;
  const path = require.resolve("../resources/extras/fablecut/anima-tools.js");
  const cached = require.cache[path];
  t.after(() => { server.close(); delete require.cache[path]; if (cached) require.cache[path] = cached; });
  process.env.ANIMA_URL = "http://127.0.0.1:" + server.address().port;
  delete require.cache[path];
  const m = require(path);
  if (prev === undefined) delete process.env.ANIMA_URL;
  else process.env.ANIMA_URL = prev;
  assert.ok(m.TOOLS.find(x => x.name === "anima_danbooru").annotations.readOnlyHint);
  const call = async args => JSON.parse(await m.call("anima_danbooru", args));
  assert.equal((await call({mode:"tags",query:"藍天"})).tags[0].searchTag,"blue_sky");
  assert.equal(seen.length,1);
  assert.equal(seen[0][1].searchParams.get("q"),"藍天");
  await assert.rejects(call({mode:"search",query:"a b c"}),/1～2/);
  await assert.rejects(call({mode:"search",query:"login=example"}),/登入/);
  await assert.rejects(call({mode:"search",query:"sky",apiKey:"example"}),/金鑰/);
  assert.equal(seen.length,1);
  assert.match((await call({mode:"status"})).hint,/尚未載入/);
  await assert.rejects(call({mode:"search",query:"sky"}),/尚未載入/);
  loaded = true;
  const search = await call({mode:"search",query:"blue_sky,clouds",limit:1});
  assert.equal(search.posts.length,1);
  assert.equal(search.posts[0].extra,undefined);
  assert.equal(seen.at(-1)[1].searchParams.get("query"),"blue_sky clouds");
  assert.equal(seen.at(-1)[1].searchParams.has("rating"),false);
  for (const rating of ["general","sensitive","questionable","explicit"]) {
    const page = await call({mode:"search",query:"mature_female solo",rating});
    assert.equal(page.rating,rating);
    assert.equal(seen.at(-1)[1].searchParams.get("rating"),rating);
  }
  await call({mode:"search",query:"rating:e mature_female solo"});
  assert.equal(seen.at(-1)[1].searchParams.get("query"),"mature_female solo");
  assert.equal(seen.at(-1)[1].searchParams.get("rating"),"explicit");
  await assert.rejects(call({mode:"search",query:"rating:e sky",rating:"general"}),/分級/);
  assert.deepEqual((await call({mode:"detail",postId:"9"})).tags.general,["blue_sky"]);
  error = true;
  await assert.rejects(call({mode:"search",query:"sky"}), e=>/拒絕/.test(e.message) && !e.message.includes("private-test-marker"));
  assert.ok(seen.every(([method])=>method==="GET"));
});
