// 設定頁「工作節點」：把第二張以上的顯示卡另外開一份 ComfyUI、把區網／SSH 遠端電腦的 ComfyUI 加進來一起分工。
// 後端 nodes.rs 的 /api/nodes；生成頁的「送到」下拉（gen.js）與任務面板的節點標籤（queue.js）也用這裡的純函式。
import { $, $$, el, api, toast, copyText } from "./util.js";
import { sshTarget, authLine, looksLikeSsh } from "./ssh.js";

const FAMS = [["anima", "Anima"], ["qwen21", "Qwen 2.1"], ["mmimage", "MiniMax H3 Image"], ["other", "其他模型"], ["video", "影片"]];

/** 純函式：勾選框資料 [{family, node, checked}] → 家族綁定 {family:[node,…]}。沒勾的家族不出現（＝哪台都行）。 */
export function bindFromChecks(rows) {
  const bind = {};
  for (const { family, node, checked } of rows || []) {
    if (!checked) continue;
    (bind[family] ??= []).push(node);
  }
  return bind;
}

/** 純函式：GET /api/nodes 的 nodes → 生成頁「送到」下拉的選項 [["", "自動分配"], [id, "名稱（排 N 件）" | "名稱（離線）"], …]。
 * 只列 enabled 的節點；若只有主節點一台在線且沒有遠端在線回 []（下拉隱藏，一台不用選）；
 * 只要 ≥2 台在線，或有任一台遠端節點在線（含本機離線、純用遠端生圖），就會列出。 */
export function nodeOptions(nodes) {
  const list = (nodes || []).filter((n) => !!n.enabled);
  const online = list.filter((n) => n.online);
  if (online.length < 2 && !online.some((n) => n.kind === "remote")) return [];
  return [["", "自動分配"],
    ...list.map((n) => [n.id, `${n.name}（${n.online ? `排 ${n.queue || 0} 件` : "離線"}）`])];
}

/** 純函式：任務在哪個節點（job.params._node，沒有＝主節點）→ 顯示名稱。沒有 _node、是主節點或找不到回 ""（佇列不顯示）。 */
export function jobNodeLabel(job, nodes) {
  const id = job?.params?._node;
  if (!id) return "";
  const n = (nodes || []).find((x) => x.id === id);
  return n && n.id !== "main" ? n.name : "";
}

/** 純函式：由一列遠端 DOM 讀出送往 /api/nodes 或 /api/nodes/test 的設定物件。 */
export function readRemoteRow(row) {
  const mode = row.dataset.mode === "ssh" ? "ssh" : "url";
  const name = row.querySelector(".nodes-name")?.value.trim() || "遠端 ComfyUI";
  const enabled = row.querySelector(".nodes-enabled")?.checked !== false;
  const e = { kind: "remote", mode, name, enabled };
  if (row.dataset.id) e.id = row.dataset.id;
  if (mode === "ssh") {
    const cmdText = row.querySelector(".nodes-ssh-cmd")?.value.trim() || "";
    const parsed = cmdText ? sshTarget(cmdText) : null;
    const host = (parsed?.host || row.querySelector(".nodes-ssh-host")?.value || "").trim();
    const port = +(parsed?.port || row.querySelector(".nodes-ssh-port")?.value || 22) || 22;
    const user = (parsed?.user || row.querySelector(".nodes-ssh-user")?.value || "root").trim() || "root";
    const remotePort = +(row.querySelector(".nodes-ssh-rport")?.value || 8188) || 8188;
    const key = (row.querySelector(".nodes-ssh-key")?.value || "").trim();
    if (!host && !row.dataset.id) return null;
    e.url = "";
    e.ssh = { host, port, user, remote_port: remotePort, key };
  } else {
    const url = (row.querySelector(".nodes-url")?.value || "").trim();
    if (!url && !row.dataset.id) return null;
    e.url = url;
  }
  const tok = (row.querySelector(".nodes-token")?.value || "").trim();
  if (tok) e.token = tok;
  if (row.dataset.hasToken && row.querySelector(".nodes-clearTok")?.checked) e.clear_token = true;
  return e;
}

/** 從畫面讀出 POST /api/nodes 的 body（{nodes, bind, ram_guard}）。token 輸入框空的就不送 token 欄位。 */
export function collectNodes(box) {
  const nodes = [];
  for (const row of $$(".nodes-local", box)) {
    if (!row.querySelector(".nodes-on").checked) continue;
    const gpu = +row.dataset.gpu;
    nodes.push({ kind: "local", name: row.dataset.name || `第 ${gpu} 號卡`, gpu, enabled: true, args: row.querySelector(".nodes-args").value.trim() });
  }
  for (const row of $$(".nodes-remote", box)) {
    const e = readRemoteRow(row);
    if (e) nodes.push(e);
  }
  const bind = bindFromChecks($$(".nodes-bind", box).map((c) => ({ family: c.dataset.family, node: c.dataset.node, checked: c.checked })));
  return { nodes, bind, ram_guard: !!$(".nodes-ramguard", box).checked };
}

const statusEl = (n) => {
  if (n?.online) {
    return el("span", { class: "nodes-status" }, el("span", { class: "nodes-dot on" }), `在線・排 ${n.queue || 0} 件`);
  }
  if (n?.mode === "ssh" && n?.tunnel_state === "up") {
    return el("span", { class: "nodes-status", title: n.local_port ? `本機通道 127.0.0.1:${n.local_port}` : "" },
      el("span", { class: "nodes-dot wait" }), "通道已開・等待 ComfyUI");
  }
  if (n?.mode === "ssh" && n?.tunnel_error) {
    return el("span", { class: "nodes-status", title: n.tunnel_error }, el("span", { class: "nodes-dot off" }), "通道斷線");
  }
  return el("span", { class: "nodes-status" }, el("span", { class: "nodes-dot off" }), "離線");
};

let cachedNodes = [];
export const lastNodes = () => cachedNodes;

/** 設定頁「工作節點」整塊：讀 /api/nodes 後畫出顯示卡、遠端 ComfyUI（支援網址／SSH 金鑰直連）、家族綁定、記憶體防呆與儲存。 */
export async function mountNodes(box) {
  let d;
  try { d = await api("/api/nodes"); }
  catch (e) { box.replaceChildren(el("div", { class: "muted sm" }, "讀不到：" + e.message)); return; }
  // 順手懶抓繪匣共用的 SSH 公鑰（與訓練台、雲端顯卡同一把，失敗不阻擋設定頁顯示）
  let pubkey = "";
  try { const k = await api("/api/agent/cloud/ssh_check", { json: {} }); pubkey = k?.pubkey || ""; } catch { /* 系統可能沒裝 OpenSSH */ }

  const nodes = d.nodes || [];
  cachedNodes = nodes;
  const main = nodes.find((n) => n.kind === "main");
  const locals = nodes.filter((n) => n.kind === "local");
  const remotes = nodes.filter((n) => n.kind === "remote");

  // 測試一台遠端：url 或 ssh 兩者皆支援；有貼新的 token 用新的測，沒有用存好的（id）
  const testRemote = async (row, btn) => {
    const body = readRemoteRow(row);
    if (!body) return toast(row.dataset.mode === "ssh" ? "先貼上 SSH 登入指令再測試" : "先填網址再測試", "err");
    if (body.mode === "ssh" && !body.ssh?.host) return toast("先貼上 SSH 登入指令再測試", "err");
    if (body.mode !== "ssh" && !body.url) return toast("先填網址再測試", "err");
    const msgEl = row.querySelector(".nodes-test-msg");
    btn.disabled = true;
    if (msgEl) { msgEl.hidden = false; msgEl.className = "nodes-test-msg muted sm"; msgEl.textContent = body.mode === "ssh" ? "SSH 測試中（最多 25 秒）…" : "測試連線中…"; }
    try {
      const r = await api("/api/nodes/test", { json: body, timeout: 35000 });
      const okText = `連上了：${r.gpu ?? "—"}，顯存 ${r.vram_gb ?? "—"} GB，ComfyUI ${r.comfy ?? "—"}`;
      toast(okText, "ok");
      if (msgEl) { msgEl.className = "nodes-test-msg ok sm"; msgEl.textContent = okText; }
    } catch (e) {
      toast(e.message, "err");
      if (msgEl) { msgEl.className = "nodes-test-msg err sm"; msgEl.textContent = e.message; }
    } finally {
      btn.disabled = false;
    }
  };

  // 重建已存 SSH 節點的通道
  const reconnectRemote = async (id, btn) => {
    btn.disabled = true;
    try {
      const r = await api(`/api/nodes/${encodeURIComponent(id)}/reconnect`, { json: {} });
      toast(r.tunnel_error ? `重連失敗：${r.tunnel_error}` : "已重建 SSH 通道，稍等幾秒看燈號變綠", r.tunnel_error ? "err" : "ok");
      setTimeout(() => mountNodes(box), 1200);
    } catch (e) { toast(e.message, "err"); }
    finally { btn.disabled = false; }
  };

  const authCmd = authLine(pubkey);

  // 遠端 ComfyUI 卡片：頂列（名稱、模式切換、啟用、測試、重連、刪除、燈號）＋ 內容區（SSH 3 步引導 或 網址列）
  const remoteBox = el("div", { class: "nodes-list" });
  const addRemote = (r = {}, defaultMode = null) => {
    const initMode = defaultMode || (r.mode === "ssh" ? "ssh" : "url");
    const row = el("div", { class: "nodes-remote nodes-card" });
    row.dataset.mode = initMode;
    if (r.id) row.dataset.id = r.id;
    if (r.has_token) row.dataset.hasToken = "1";

    const nameInput = el("input", { type: "text", class: "nodes-name", placeholder: initMode === "ssh" ? "例如 AutoDL 4090" : "例如 書房", value: r.name || "", spellcheck: "false" });
    const btnSsh = el("button", { type: "button", class: `nodes-mode-btn${initMode === "ssh" ? " on" : ""}` }, "SSH 金鑰直連");
    const btnUrl = el("button", { type: "button", class: `nodes-mode-btn${initMode === "url" ? " on" : ""}` }, "直接填網址");
    const modeSwitch = el("div", { class: "nodes-mode" }, btnSsh, btnUrl);

    // --- 網址模式面板 ---
    const urlInput = el("input", { type: "text", class: "nodes-url", placeholder: "http://192.168.1.5:8188", value: r.url || "", spellcheck: "false" });
    const sshSuggest = el("div", { class: "nodes-ssh-hint sm", hidden: true });
    const urlPane = el("div", { class: "nodes-pane", hidden: initMode !== "url" },
      el("div", { class: "nodes-row" },
        el("span", { class: "nodes-f nodes-f-url" }, el("span", { class: "sub" }, "ComfyUI 網址"), urlInput)),
      sshSuggest);

    // --- SSH 金鑰直連面板（比照訓練台 3 步流程） ---
    const s = r.ssh || {};
    const cmdLineInit = s.host ? `ssh -p ${s.port || 22} ${s.user || "root"}@${s.host}` : "";
    const sshCmd = el("input", { type: "text", class: "nodes-ssh-cmd", placeholder: "例如 ssh -p 46623 root@i-2.gpushare.com", value: cmdLineInit, spellcheck: "false" });
    const sshHost = el("input", { type: "text", class: "nodes-ssh-host", value: s.host || "", placeholder: "主機位址", spellcheck: "false" });
    const sshPort = el("input", { type: "number", class: "nodes-ssh-port", min: 1, max: 65535, value: String(s.port || 22) });
    const sshUser = el("input", { type: "text", class: "nodes-ssh-user", value: s.user || "root", placeholder: "root", spellcheck: "false" });
    const sshRport = el("input", { type: "number", class: "nodes-ssh-rport", min: 1, max: 65535, value: String(s.remote_port || 8188) });
    const sshKey = el("input", { type: "text", class: "nodes-ssh-key", value: s.key || "", placeholder: "留空＝用繪匣共用金鑰", spellcheck: "false" });
    const sshSeen = el("div", { class: "muted sm" },
      s.host ? `目前目標：帳號 ${s.user || "root"}、主機 ${s.host}、SSH 埠 ${s.port || 22} → 遠端 ComfyUI 埠 ${s.remote_port || 8188}` : "貼上租機網站的 SSH 登入指令，會自動拆開帳號／主機／埠（不用交出密碼）");

    const syncFromCmd = () => {
      const v = sshCmd.value.trim();
      if (!v) { sshSeen.textContent = "還沒貼 SSH 登入指令"; return; }
      const t = sshTarget(v);
      if (t) {
        sshHost.value = t.host;
        sshPort.value = String(t.port);
        sshUser.value = t.user;
        sshSeen.textContent = `認出來了：帳號 ${t.user}、主機 ${t.host}、SSH 埠 ${t.port} → 遠端 ComfyUI 埠 ${sshRport.value || 8188}`;
      } else {
        sshSeen.textContent = "認不出來：要像 ssh -p 46623 root@主機 這樣的一行（或到下方進階手動填）";
      }
    };
    sshCmd.addEventListener("input", syncFromCmd);
    sshRport.addEventListener("input", () => {
      if (sshHost.value.trim()) {
        sshSeen.textContent = `目前目標：帳號 ${sshUser.value || "root"}、主機 ${sshHost.value.trim()}、SSH 埠 ${sshPort.value || 22} → 遠端 ComfyUI 埠 ${sshRport.value || 8188}`;
      }
    });

    const authBlock = authCmd
      ? el("div", { class: "nodes-auth" },
          el("div", { class: "muted sm" }, "2. 讓那台機器認得繪匣（同一台只要做一次；跟訓練台共用同一把公鑰，訓練台授權過可略過）："),
          el("pre", { class: "nodes-auth-pre" }, authCmd),
          el("div", { class: "row gap wrap" },
            el("button", { class: "akey sm", type: "button", onclick: async () => { await copyText(authCmd); toast("複製好了，貼到遠端終端機按 Enter", "ok"); } }, "複製授權指令"),
            el("button", { class: "akey sm", type: "button", onclick: async () => { await copyText(pubkey); toast("公鑰複製好了", "ok"); } }, "只複製公鑰")))
      : el("div", { class: "warnbox sm" }, "產生不出繪匣的 SSH 金鑰：請確認 Windows「選用功能 → OpenSSH 用戶端」已安裝。");

    const sshPane = el("div", { class: "nodes-pane nodes-ssh-box", hidden: initMode !== "ssh" },
      el("div", { class: "muted sm" }, "1. 貼上那台機器的 SSH 登入指令與遠端 ComfyUI 埠（繪匣自動建加密本機通道，免開公網埠）："),
      el("div", { class: "nodes-row" },
        el("span", { class: "nodes-f nodes-f-url" }, el("span", { class: "sub" }, "SSH 登入指令"), sshCmd),
        el("span", { class: "nodes-f nodes-f-sm" }, el("span", { class: "sub" }, "遠端 ComfyUI 埠"), sshRport)),
      sshSeen,
      authBlock,
      r.tunnel_error ? el("div", { class: "warnbox sm" }, `通道狀態：${r.tunnel_error}`) : null,
      el("details", { class: "fold sm" },
        el("summary", {}, "手動欄位與進階（自訂私鑰檔）"),
        el("div", { class: "nodes-row" },
          el("span", { class: "nodes-f" }, el("span", { class: "sub" }, "主機"), sshHost),
          el("span", { class: "nodes-f nodes-f-sm" }, el("span", { class: "sub" }, "SSH 埠"), sshPort),
          el("span", { class: "nodes-f nodes-f-sm" }, el("span", { class: "sub" }, "帳號"), sshUser),
          el("span", { class: "nodes-f nodes-f-url" }, el("span", { class: "sub" }, "自訂私鑰檔（選填）"), sshKey))));

    // 共通選填：ComfyUI Bearer token
    const tokRow = el("details", { class: "fold sm", open: !!r.has_token },
      el("summary", {}, r.has_token ? "連線 token（已設定）" : "連線 token（遠端 ComfyUI 有設密碼才需要）"),
      el("div", { class: "nodes-row" },
        el("span", { class: "nodes-f nodes-f-url" }, el("span", { class: "sub" }, "連線 token"),
          el("input", { type: "password", class: "nodes-token", placeholder: r.has_token ? "已存（留空＝不改）" : "沒有就留空", autocomplete: "new-password" })),
        r.has_token ? el("label", { class: "check inline" }, el("input", { type: "checkbox", class: "nodes-clearTok" }), "清掉 token") : null));

    const setMode = (m) => {
      row.dataset.mode = m;
      btnSsh.classList.toggle("on", m === "ssh");
      btnUrl.classList.toggle("on", m === "url");
      sshPane.hidden = m !== "ssh";
      urlPane.hidden = m !== "url";
      nameInput.placeholder = m === "ssh" ? "例如 AutoDL 4090" : "例如 書房";
    };
    btnSsh.onclick = () => setMode("ssh");
    btnUrl.onclick = () => setMode("url");

    // 網址欄若貼了 AutoDL / Vast.ai 的 SSH 位址，自動提示一鍵轉 SSH 模式
    urlInput.addEventListener("input", () => {
      const val = urlInput.value.trim();
      if (looksLikeSsh(val)) {
        sshSuggest.hidden = false;
        sshSuggest.replaceChildren(
          "這看起來是算力機的 SSH 位址，直接用網址會連不上：",
          el("button", { class: "link sm", type: "button", onclick: () => {
            sshCmd.value = val;
            urlInput.value = "";
            sshSuggest.hidden = true;
            setMode("ssh");
            syncFromCmd();
          } }, "改用 SSH 金鑰直連 →"));
      } else {
        sshSuggest.hidden = true;
      }
    });

    const testMsg = el("div", { class: "nodes-test-msg muted sm", hidden: true });
    const head = el("div", { class: "nodes-row nodes-card-head" },
      el("span", { class: "nodes-f" }, el("span", { class: "sub" }, "名稱"), nameInput),
      modeSwitch,
      el("label", { class: "check inline" }, el("input", { type: "checkbox", class: "nodes-enabled", checked: r.enabled !== false }), "啟用"),
      el("button", { class: "btn sm", type: "button", onclick: (e) => testRemote(row, e.target) }, "測試連線"),
      (r.id && initMode === "ssh") ? el("button", { class: "btn sm", type: "button", title: "遠端算力機剛開機或斷線時重建本機通道", onclick: (e) => reconnectRemote(r.id, e.target) }, "重連通道") : null,
      el("button", { class: "btn sm danger", type: "button", title: "只從畫面拿掉，按「儲存」才真的刪掉", onclick: () => row.remove() }, "刪除"),
      statusEl(r));

    row.append(head, sshPane, urlPane, tokRow, testMsg);
    remoteBox.append(row);
  };
  remotes.forEach((r) => addRemote(r));

  // 本機顯示卡：每張卡一列；index 0 是主節點自己在用，不能勾
  const gpus = d.gpus || [];
  const localRows = [];
  if (gpus.length <= 1) localRows.push(el("div", { class: "muted sm" }, "這台電腦只找到一張 NVIDIA 顯示卡"));
  else for (const g of gpus) {
    const node = locals.find((n) => n.gpu === g.index);
    const row = el("div", { class: g.index === 0 ? "nodes-row nodes-mainrow" : "nodes-row nodes-local", "data-gpu": g.index, "data-name": node?.name || g.name },
      el("span", { class: "nodes-gpu" }, g.name),
      el("span", { class: "muted sm" }, `顯存 ${(g.vram_mb / 1024).toFixed(1)} GB`));
    if (g.index === 0) row.append(el("span", { class: "nodes-status" }, "主節點用這張"));
    else {
      row.append(el("label", { class: "check inline" }, el("input", { type: "checkbox", class: "nodes-on", checked: !!node?.enabled }), "用這張卡另外開一個 ComfyUI"),
        el("input", { type: "text", class: "nodes-args", placeholder: "例如 --lowvram", value: node?.args || "", spellcheck: "false" }));
      if (node) row.append(statusEl(node));
    }
    localRows.push(row);
  }
  for (const node of locals.filter((n) => !gpus.some((g) => g.index === n.gpu))) {
    localRows.push(el("div", { class: "nodes-row nodes-local", "data-gpu": node.gpu, "data-name": node.name },
      el("span", { class: "nodes-gpu" }, `第 ${node.gpu} 號卡`),
      el("span", { class: "muted sm" }, "現在偵測不到這張卡"),
      el("label", { class: "check inline" }, el("input", { type: "checkbox", class: "nodes-on", checked: !!node.enabled }), "用這張卡另外開一個 ComfyUI"),
      el("input", { type: "text", class: "nodes-args", placeholder: "例如 --lowvram", value: node.args || "", spellcheck: "false" }),
      statusEl(node)));
  }

  // 家族綁定：每個家族一列、每個節點（含主節點）一個勾選框
  const targets = [main, ...locals, ...remotes].filter(Boolean);
  const bindRows = [];
  for (const [fam, famName] of FAMS) {
    const checked = new Set((d.bind || {})[fam] || []);
    bindRows.push(el("div", { class: "nodes-row" },
      el("span", { class: "nodes-bindf" }, famName),
      ...targets.map((n) => el("label", { class: "check inline nodes-bindcell" },
        el("input", { type: "checkbox", class: "nodes-bind", "data-family": fam, "data-node": n.id, checked: checked.has(n.id) }), n.name))));
  }

  const restartBox = el("div", { class: "warnbox sm", hidden: true },
    "本機顯示卡的設定要重開 ComfyUI 才會生效。",
    ...(d.can_restart ? [el("button", { class: "akey sm", type: "button", onclick: async () => {
      try { await api("/api/models/restart_comfy", { json: {} }); toast("ComfyUI 重開中，大約半分鐘後就照新設定開機", "ok"); }
      catch (e) { toast(e.message, "err"); }
    } }, "現在重開 ComfyUI")] : []));

  box.replaceChildren(
    el("div", { class: "muted sm" }, "一台 ComfyUI 一次只畫一張。有兩張以上的 N 卡、或區網／租的算力機（AutoDL、Vast.ai、RunPod…）也開著 ComfyUI，可以加進來一起分工；在主生成頁的「送到」選遠端節點時，模型與 LoRA 下拉會自動切換成那台遠端電腦的清單。"),
    el("div", { class: "nodes-sec" }, el("span", { class: "sub" }, "本機顯示卡"), ...localRows),
    el("div", { class: "nodes-sec" }, el("span", { class: "sub" }, "遠端 ComfyUI"),
      remoteBox,
      el("div", { class: "row gap wrap" },
        el("button", { class: "akey sm go", type: "button", onclick: () => addRemote({}, "ssh") }, "＋加一台 SSH 遠端 ComfyUI"),
        el("button", { class: "akey sm", type: "button", onclick: () => addRemote({}, "url") }, "＋加一台網址 ComfyUI"))),
    el("div", { class: "nodes-sec" }, el("span", { class: "sub" }, "家族綁定"), ...bindRows,
      el("div", { class: "muted sm" }, "勾了就只送到勾的那幾台（例如大模型只給顯存大的卡）。不勾＝自動。")),
    el("label", { class: "check" }, el("input", { type: "checkbox", class: "nodes-ramguard", checked: !!d.ram_guard }),
      `電腦記憶體不到 ${d.ram_guard_gb} GB 時，Qwen 2.1 和影片一次只跑一件（避免記憶體爆掉）`),
    el("div", { class: "muted sm" }, `這台電腦：${d.ram_gb} GB`),
    el("div", { class: "row gap wrap" }, el("button", { class: "akey sm go", type: "button", onclick: async (e) => {
      const btn = e.target;
      btn.disabled = true;
      try {
        const r = await api("/api/nodes", { json: collectNodes(box) });
        toast("存好了", "ok");
        refreshGenNode();
        if (r.restart_needed) restartBox.hidden = false;
        else mountNodes(box);
      } catch (e) { toast(e.message, "err"); }
      finally { btn.disabled = false; }
    } }, "儲存")),
    restartBox);
}

/** 生成頁「送到」下拉：讀 /api/nodes 填選項；保留原本選的值，並回傳最新節點清單供 gen.js 判斷遠端模型切換。 */
export async function refreshGenNode() {
  const wrap = $("#genNodeWrap"), sel = $("#genNode"), cfgBtn = $("#genNodeCfg");
  if (!wrap || !sel) return [];
  try {
    const d = await api("/api/nodes");
    cachedNodes = d.nodes || [];
    const opts = nodeOptions(cachedNodes);
    const cur = sel.value;
    sel.replaceChildren(...opts.map(([v, label]) => el("option", { value: v }, label)));
    if (opts.length) {
      wrap.hidden = false;
      if (opts.some(([v]) => v === cur)) sel.value = cur;
      if (cfgBtn) cfgBtn.textContent = "⚙";
    } else {
      wrap.hidden = true;
      if (cfgBtn) cfgBtn.textContent = "遠端 ComfyUI";
    }
    return cachedNodes;
  } catch {
    wrap.hidden = true;
    return [];
  }
}
