// 只讀預覽站：畫面用這份工作樹的 ui/，資料借正在開的繪匣（預設 8190）。改 CSS／JS 重新整理就看得到，不用編譯。
// 會改東西的請求（POST／PUT／PATCH／DELETE）一律擋下，不會動到使用者的資料。
// 用法：node tools/ui_audit/preview.mjs [--port 8193] [--api http://127.0.0.1:8190]
import http from 'node:http';
import net from 'node:net';
import { readFile } from 'node:fs/promises';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { parseArgs } from 'node:util';

const { values } = parseArgs({ options: { port: { type: 'string', default: '8193' }, api: { type: 'string', default: 'http://127.0.0.1:8190' } } });
const api = new URL(values.api), port = Number(values.port);
const ui = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '../../ui');
const TYPES = { '.html': 'text/html; charset=utf-8', '.css': 'text/css; charset=utf-8', '.js': 'text/javascript; charset=utf-8', '.mjs': 'text/javascript; charset=utf-8',
  '.json': 'application/json', '.svg': 'image/svg+xml', '.png': 'image/png', '.jpg': 'image/jpeg', '.webp': 'image/webp', '.woff2': 'font/woff2', '.wasm': 'application/wasm' };

async function sendFile(res, file) {
  const inside = path.resolve(file);
  if (inside !== ui && !inside.startsWith(ui + path.sep)) { res.writeHead(403).end(); return; }
  try {
    const body = await readFile(inside);
    res.writeHead(200, { 'content-type': TYPES[path.extname(inside).toLowerCase()] ?? 'application/octet-stream', 'cache-control': 'no-store' }).end(body);
  } catch { res.writeHead(404).end(); }
}

const forwarded = req => ({ ...req.headers, host: api.host, ...(req.headers.origin ? { origin: api.origin } : {}) });

const server = http.createServer((req, res) => {
  const url = new URL(req.url, 'http://x');
  if (url.pathname === '/') return sendFile(res, path.join(ui, 'index.html'));
  if (url.pathname.startsWith('/static/')) return sendFile(res, path.join(ui, decodeURIComponent(url.pathname.slice(8))));
  if (!['GET', 'HEAD'].includes(req.method)) {
    res.writeHead(403, { 'content-type': 'application/json' }).end(JSON.stringify({ detail: '預覽站只能看，不能改' }));
    return;
  }
  const up = http.request({ host: api.hostname, port: api.port, method: req.method, path: req.url, headers: forwarded(req) }, r => {
    res.writeHead(r.statusCode, r.headers);
    r.pipe(res);
  });
  up.on('error', () => { if (!res.headersSent) res.writeHead(502); res.end(); });
  res.on('close', () => up.destroy());
  up.end();
});
server.on('upgrade', (req, socket, head) => {
  const up = net.connect(Number(api.port), api.hostname, () => {
    up.write(`${req.method} ${req.url} HTTP/1.1\r\n` + Object.entries(forwarded(req)).map(([k, v]) => `${k}: ${v}`).join('\r\n') + '\r\n\r\n');
    if (head.length) up.write(head);
    up.pipe(socket).pipe(up);
  });
  up.on('error', () => socket.destroy());
  socket.on('error', () => up.destroy());
});
server.listen(port, '127.0.0.1', () => console.log(`預覽站 http://127.0.0.1:${port}（資料來自 ${api.origin}，只讀）`));
