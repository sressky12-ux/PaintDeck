// 共用 SSH 指令拆解與公鑰授權工具（訓練台 train.js 與設定頁遠端 ComfyUI nodes.js 共用）

/** 貼過來的 SSH 登入指令 → {host, port, user}；也收「主機:埠」和貼錯成 http://主機:埠/ 的；認不出＝null */
export function sshTarget(text) {
  const t = String(text || "").trim().replace(/^[a-z]+:\/\//i, "").replace(/\/+$/, "").split(/\s+/).filter(Boolean);
  let host = "", port = 0, user = "";
  for (let i = 0; i < t.length; i++) {
    const w = t[i];
    if (w === "-p" && t[i + 1]) { port = +t[++i]; continue; }
    if (/^-p\d+$/.test(w)) { port = +w.slice(2); continue; }
    if (w === "-l" && t[i + 1]) { user = t[++i]; continue; }
    if (/^-[LRDiIoJFEcmOQSWbBw]$/.test(w)) { i++; continue; }  // 帶參數的選項：連參數一起跳過
    if (w.startsWith("-") || w === "ssh") continue;
    const m = w.match(/^(?:([\w.-]+)@)?([\w.-]+)(?::(\d{1,5}))?$/);
    if (m && !host) { if (m[1]) user = m[1]; host = m[2]; if (m[3]) port = +m[3]; }
  }
  if (!host || !/[a-z0-9]/i.test(host)) return null;
  return { host, port: port >= 1 && port <= 65535 ? port : 22, user: user || "root" };
}

/** 在那台機器的終端機貼一次，它就認得繪匣的公鑰（不用把密碼給繪匣） */
export function authLine(pub) {
  const k = String(pub || "").trim();
  return k ? `mkdir -p ~/.ssh && chmod 700 ~/.ssh && echo '${k}' >> ~/.ssh/authorized_keys && chmod 600 ~/.ssh/authorized_keys` : "";
}

/** 網址欄填的其實是常見算力平台（AutoDL、恆源雲、Vast.ai…）的 SSH 位址 → true */
export function looksLikeSsh(url) {
  return /(gpushare\.com|seetacloud\.com|autodl\.|matpool\.|featurize\.|vast\.ai)/i.test(String(url || ""));
}
