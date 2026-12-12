const { test } = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const vm = require('node:vm');

function makeDom() {
  const listeners = new Map();
  const byId = new Map();

  class FakeClassList {
    constructor(el) { this.el = el; }
    _list() { return (this.el.attrs.class || '').split(/\s+/).filter(Boolean); }
    contains(c) { return this._list().includes(c); }
    add(...cs) {
      const s = new Set(this._list());
      for (const c of cs) s.add(c);
      this.el.attrs.class = [...s].join(' ');
    }
    remove(...cs) {
      const drop = new Set(cs);
      this.el.attrs.class = this._list().filter((c) => !drop.has(c)).join(' ');
    }
  }

  class FakeElement {
    constructor(tag, attrs = {}, kids = []) {
      this.tagName = tag.toUpperCase();
      this.nodeType = 1;
      this.attrs = {};
      this.children = [];
      this.parentElement = null;
      this.hidden = false;
      this.disabled = false;
      this.isConnected = true;
      this.textContent = '';
      this._listeners = new Map();
      this.classList = new FakeClassList(this);
      for (const [k, v] of Object.entries(attrs)) {
        if (k === 'hidden') this.hidden = Boolean(v);
        else if (k === 'disabled') this.disabled = Boolean(v);
        else if (k === 'id') { this.id = v; this.attrs.id = v; byId.set(v, this); }
        else if (k === 'class') this.attrs.class = v;
        else if (k === 'textContent') this.textContent = v;
        else if (k.startsWith('on')) this.addEventListener(k.slice(2), v);
        else if (v !== undefined && v !== null && v !== false) this.attrs[k] = v === true ? '' : String(v);
      }
      this.append(...kids);
    }
    get id() { return this.attrs.id || ''; }
    set id(v) {
      if (this.attrs.id) byId.delete(this.attrs.id);
      if (v) { this.attrs.id = v; byId.set(v, this); }
      else delete this.attrs.id;
    }
    get className() { return this.attrs.class || ''; }
    set className(v) { this.attrs.class = v; }
    getAttribute(k) {
      if (k === 'id') return this.id || null;
      return Object.prototype.hasOwnProperty.call(this.attrs, k) ? this.attrs[k] : null;
    }
    setAttribute(k, v) {
      if (k === 'id') this.id = String(v);
      else this.attrs[k] = String(v);
    }
    hasAttribute(k) { return this.getAttribute(k) !== null; }
    append(...kids) {
      for (const k of kids.flat()) {
        if (k === null || k === undefined) continue;
        if (typeof k === 'string') {
          this.textContent += k;
        } else {
          k.parentElement = this;
          this.children.push(k);
        }
      }
    }
    replaceChildren(...kids) {
      this.children = [];
      this.textContent = '';
      this.append(...kids);
    }
    set innerHTML(v) {
      this.children = [];
      this.textContent = String(v || '');
    }
    contains(node) {
      for (let cur = node; cur; cur = cur.parentElement) {
        if (cur === this) return true;
      }
      return false;
    }
    focus() {
      document.activeElement = this;
    }
    addEventListener(type, fn) {
      if (!this._listeners.has(type)) this._listeners.set(type, []);
      this._listeners.get(type).push(fn);
    }
    dispatchEvent(type, event) {
      for (const fn of this._listeners.get(type) || []) fn(event);
    }
    matches(sel) {
      return sel.split(',').map((s) => s.trim()).some((part) => matchSimple(this, part));
    }
    closest(sel) {
      for (let cur = this; cur; cur = cur.parentElement) {
        if (cur.matches(sel)) return cur;
      }
      return null;
    }
    querySelectorAll(sel) {
      const out = [];
      const walk = (node) => {
        for (const c of node.children) {
          if (c.matches(sel)) out.push(c);
          walk(c);
        }
      };
      walk(this);
      return out;
    }
    querySelector(sel) { return this.querySelectorAll(sel)[0] || null; }
    pause() { this.paused = true; }
  }

  function matchSingle(el, part) {
    if (part === '[data-close]') return el.hasAttribute('data-close');
    if (part === '[hidden]') return Boolean(el.hidden);
    if (part === '.modal') return el.classList.contains('modal');
    if (part === 'b' || part === 'h1' || part === 'h2' || part === 'h3' || part === 'video' || part === 'summary') {
      return el.tagName === part.toUpperCase();
    }
    if (part === 'a[href]') return el.tagName === 'A' && el.hasAttribute('href');
    if (part === 'button:not([disabled])') return el.tagName === 'BUTTON' && !el.disabled;
    if (part === 'input:not([disabled]):not([type="hidden"])') return el.tagName === 'INPUT' && !el.disabled && el.getAttribute('type') !== 'hidden';
    if (part === 'select:not([disabled])') return el.tagName === 'SELECT' && !el.disabled;
    if (part === 'textarea:not([disabled])') return el.tagName === 'TEXTAREA' && !el.disabled;
    if (part === '[tabindex]:not([tabindex="-1"])') return el.hasAttribute('tabindex') && el.getAttribute('tabindex') !== '-1';
    if (part.startsWith('#')) return el.id === part.slice(1);
    if (part.startsWith('.')) return el.classList.contains(part.slice(1));
    return false;
  }

  function matchSimple(el, part) {
    if (part.includes('>')) {
      const segs = part.split('>').map((s) => s.trim());
      if (!matchSingle(el, segs[segs.length - 1])) return false;
      let cur = el.parentElement;
      for (let i = segs.length - 2; i >= 0; i--) {
        if (!cur || !matchSingle(cur, segs[i])) return false;
        cur = cur.parentElement;
      }
      return true;
    }
    return matchSingle(el, part);
  }

  const body = new FakeElement('body');
  const document = {
    body,
    activeElement: body,
    querySelector: (s) => (s.startsWith('#') ? byId.get(s.slice(1)) || null : body.querySelector(s)),
    querySelectorAll: (s) => body.querySelectorAll(s),
    getElementById: (id) => byId.get(id) || null,
    createElement: (tag) => new FakeElement(tag),
    createTextNode: (t) => String(t),
    addEventListener(type, fn) {
      if (!listeners.has(type)) listeners.set(type, []);
      listeners.get(type).push(fn);
    },
    dispatch(type, event) {
      for (const fn of listeners.get(type) || []) fn(event);
    },
  };

  const makeEl = (tag, attrs = {}, ...kids) => new FakeElement(tag, attrs, kids);
  return { document, body, makeEl };
}

function loadUtil(document) {
  const src = fs.readFileSync(path.join(__dirname, '../ui/js/util.js'), 'utf8')
    .replace(/^export /gm, '');
  const context = vm.createContext({
    document,
    WeakMap,
    Set,
    Map,
    setTimeout,
    clearTimeout,
    AbortController,
    fetch: async () => ({ ok: true, json: async () => ({}) }),
  });
  vm.runInContext(src + '\nglobalThis.__exp = { $, $$, el, openModal, closeModal };', context);
  return context.__exp;
}

test('一般浮層加上可讀標題與 dialog 屬性，保留既有屬性與隱藏標題', () => {
  const { document, body, makeEl } = makeDom();
  const { openModal } = loadUtil(document);

  const m1 = makeEl('div', { id: 'm1', class: 'modal', hidden: true },
    makeEl('div', { class: 'dialog' },
      makeEl('div', { class: 'row' }, makeEl('b', { id: 'm1Title', textContent: '浮層標題' })),
      makeEl('button', { type: 'button', textContent: '確定' })));
  const m2 = makeEl('div', { id: 'm2', class: 'modal', hidden: true },
    makeEl('div', { class: 'dialog' },
      makeEl('div', { class: 'row' },
        makeEl('b', { hidden: true, textContent: '隱藏標題' }),
        makeEl('b', { textContent: '顯示標題' })),
      makeEl('button', { type: 'button', textContent: '關閉' })));
  const m3 = makeEl('div', { id: 'm3', class: 'modal', hidden: true, role: 'dialog', 'aria-label': '自訂標題' },
    makeEl('b', { textContent: '不覆蓋' }));
  body.append(m1, m2, m3);

  openModal('#m1');
  assert.equal(m1.getAttribute('role'), 'dialog');
  assert.equal(m1.getAttribute('aria-modal'), 'true');
  assert.equal(m1.getAttribute('aria-labelledby'), 'm1Title');

  openModal('#m2');
  assert.equal(m2.getAttribute('aria-label'), '顯示標題');

  openModal('#m3');
  assert.equal(m3.getAttribute('aria-label'), '自訂標題');
});

test('焦點進入、不干擾自訂 focus、Tab 循環與關閉後復原焦點（含疊層）', () => {
  const { document, body, makeEl } = makeDom();
  const { openModal, closeModal } = loadUtil(document);

  const opener = makeEl('button', { id: 'opener', type: 'button', textContent: '開啟' });
  const aClose = makeEl('button', { id: 'aClose', type: 'button', 'data-close': true, textContent: '關 A' });
  const aOpenB = makeEl('button', { id: 'aOpenB', type: 'button', textContent: '開 B' });
  const modalA = makeEl('div', { id: 'modalA', class: 'modal', hidden: true },
    makeEl('div', { class: 'dialog' }, makeEl('b', { textContent: 'A' }), aClose, aOpenB));

  const bClose = makeEl('button', { id: 'bClose', type: 'button', 'data-close': true, textContent: '關 B' });
  const bInput = makeEl('input', { id: 'bInput', type: 'text' });
  const bSave = makeEl('button', { id: 'bSave', type: 'button', textContent: '存' });
  const vid = makeEl('video', { id: 'bVid' });
  const modalB = makeEl('div', { id: 'modalB', class: 'modal', hidden: true },
    makeEl('div', { class: 'dialog' }, makeEl('b', { textContent: 'B' }), bClose, bInput, bSave, vid));

  const emptyModal = makeEl('div', { id: 'emptyModal', class: 'modal', hidden: true },
    makeEl('div', { class: 'dialog' }, makeEl('b', { textContent: '空' })));

  body.append(opener, modalA, modalB, emptyModal);

  opener.focus();
  openModal('#modalA');
  assert.equal(document.activeElement, aClose);

  // 模擬呼叫端在 openModal 後自訂 focus
  aOpenB.focus();
  assert.equal(document.activeElement, aOpenB);

  // 在 modalA 最後一個元件按 Tab → 回到 aClose
  let prevented = false;
  document.dispatch('keydown', { key: 'Tab', shiftKey: false, defaultPrevented: false, preventDefault() { prevented = true; } });
  assert.equal(prevented, true);
  assert.equal(document.activeElement, aClose);

  // 從 modalA 開啟疊層 modalB（opener 應記為 aOpenB）
  aOpenB.focus();
  openModal('#modalB');
  assert.equal(document.activeElement, bClose);

  // Shift+Tab 在 bClose → 跳到 bSave
  prevented = false;
  document.dispatch('keydown', { key: 'Tab', shiftKey: true, defaultPrevented: false, preventDefault() { prevented = true; } });
  assert.equal(prevented, true);
  assert.equal(document.activeElement, bSave);

  // 已 preventDefault 或帶修飾鍵的 Tab 不干擾
  prevented = false;
  document.dispatch('keydown', { key: 'Tab', shiftKey: false, ctrlKey: true, defaultPrevented: false, preventDefault() { prevented = true; } });
  assert.equal(prevented, false);
  assert.equal(document.activeElement, bSave);

  // 關閉 modalB → 停影片且焦點回到 aOpenB
  closeModal('#modalB');
  assert.equal(modalB.hidden, true);
  assert.equal(vid.paused, true);
  assert.equal(document.activeElement, aOpenB);

  // 點擊 [data-close] 關閉 modalA → 焦點回到 opener
  aClose.focus();
  document.dispatch('click', { target: aClose });
  assert.equal(modalA.hidden, true);
  assert.equal(document.activeElement, opener);

  // 無可聚焦子元件的浮層 → focus 到浮層本體（tabindex="-1"）
  openModal('#emptyModal');
  assert.equal(emptyModal.getAttribute('tabindex'), '-1');
  assert.equal(document.activeElement, emptyModal);
  closeModal('#emptyModal');
  assert.equal(document.activeElement, opener);
});

test('galPicker 縮圖支援鍵盤 Enter 與 Space 選取，遺失檔案顯示提示不關閉', async () => {
  const { document, body, makeEl } = makeDom();
  const util = loadUtil(document);
  const toasts = [];
  const chosen = [];

  const opener = makeEl('button', { id: 'pickBtn', type: 'button', textContent: '挑圖' });
  const gpTitle = makeEl('b', { id: 'gpTitle', textContent: '從圖庫選一張' });
  const gpClose = makeEl('button', { id: 'gpClose', type: 'button', 'data-close': true, textContent: '關閉' });
  const gpGrid = makeEl('div', { id: 'gpGrid' });
  const galPicker = makeEl('div', { id: 'galPicker', class: 'modal', hidden: true },
    makeEl('div', { class: 'dialog' }, makeEl('div', { class: 'row' }, gpTitle, gpClose), gpGrid));
  body.append(opener, galPicker);

  const src = fs.readFileSync(path.join(__dirname, '../ui/js/gallery.js'), 'utf8')
    .replace(/^import .*;\r?\n/gm, '')
    .replace(/^export /gm, '');
  const context = vm.createContext({
    $: util.$,
    $$: util.$$,
    el: util.el,
    api: async () => ({
      items: [
        { id: 1, filename: 'a.png', prompt: 'cat girl', missing: false },
        { id: 2, filename: 'b.png', idea: 'missing pic', missing: true },
      ],
    }),
    toast: (m, k) => toasts.push([m, k]),
    debounce: (f) => f,
    openModal: util.openModal,
    closeModal: util.closeModal,
    modeName: {},
    store: { get: (_k, d) => d, set() {} },
    copyText: async () => {},
    typing: () => false,
    isVideo: (r) => /\.(mp4|webm|mkv)$/i.test(r?.filename || ''),
    IMAGE_ONLY_ACTS: [],
    VIDEO_ONLY_ACTS: [],
    fmtSecs: String,
    galleryImgUrl: (id) => `/img/${id}`,
    galleryThumbUrl: (id) => `/thumb/${id}`,
    app: { page: 'gallery' },
    initGalleryImport: () => {},
    document,
    setTimeout,
    clearTimeout,
  });
  vm.runInContext(src + '\nglobalThis.__pick = pickFromGallery;', context);

  opener.focus();
  await context.__pick((rec) => chosen.push(rec));
  assert.equal(galPicker.hidden, false);
  assert.equal(galPicker.getAttribute('aria-labelledby'), 'gpTitle');
  assert.equal(gpGrid.children.length, 2);

  const [okTile, missTile] = gpGrid.children;
  assert.equal(okTile.getAttribute('tabindex'), '0');
  assert.equal(okTile.getAttribute('role'), 'button');
  assert.equal(okTile.getAttribute('aria-label'), 'cat girl');

  // 遺失檔案按 Space → toast 且不關閉
  let p1 = false;
  missTile.dispatchEvent('keydown', { key: ' ', preventDefault() { p1 = true; } });
  assert.equal(p1, true);
  assert.equal(toasts.length, 1);
  assert.equal(galPicker.hidden, false);
  assert.equal(chosen.length, 0);

  // 正常縮圖按 Enter → 關閉浮層、復原焦點並回傳該筆紀錄
  okTile.focus();
  let p2 = false;
  okTile.dispatchEvent('keydown', { key: 'Enter', preventDefault() { p2 = true; } });
  assert.equal(p2, true);
  assert.equal(galPicker.hidden, true);
  assert.equal(document.activeElement, opener);
  assert.deepEqual(chosen.map((x) => x.id), [1]);
});
