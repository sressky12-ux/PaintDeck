const { test } = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const vm = require('node:vm');

const read = file => fs.readFileSync(path.join(__dirname, '..', file), 'utf8');
const html = read('ui/index.html');
const css = read('ui/css/app.css');
const stage = read('ui/js/stage.js');

function setup(wide = true) {
  const node = (attrs = {}, children = []) => {
    const classes = new Set();
    return {
      ...attrs, children, attrs: { ...attrs },
      classList: { toggle: (name, on) => on ? classes.add(name) : classes.delete(name), contains: name => classes.has(name) },
      getAttribute(name) { return this.attrs[name]; },
      setAttribute(name, value) { this.attrs[name] = value; },
      removeAttribute(name) { delete this.attrs[name]; },
      addEventListener() {},
      prepend(child) { this.children.unshift(child); },
    };
  };
  const prompt = node(), tasks = node(), page = node(), tasksBtn = node();
  page.classList.toggle('on', true);
  let onResize, onPageClass, comparison, dockOpen = true;
  const viewport = { matches: wide, addEventListener(_type, cb) { onResize = cb; } };
  const context = vm.createContext({
    $: selector => selector.includes('bottom') ? prompt : tasks,
    el: (_tag, attrs, ...children) => node(attrs, children),
    setWide(wide) { comparison = wide; },
    matchMedia(query) { assert.equal(query, '(min-width: 1400px)'); return viewport; },
    addEventListener() {},
    MutationObserver: class { constructor(cb) { onPageClass = cb; } observe() {} },
    debounce: fn => fn,
    page, tasksBtn, dockApi: { zoneOpen: () => dockOpen, toggleZone() { dockOpen = !dockOpen; } },
  });
  const source = stage.replace(/^import .*;\r?\n/gm, '').replace(/^export /gm, '');
  vm.runInContext(source + '\ninitLayout(page, tasksBtn, dockApi);', context);
  return {
    prompt, tasks, tasksBtn, page, tabs: page.children[0],
    get comparison() { return comparison; },
    resize(wide) { viewport.matches = wide; onResize(); },
    showGen(show) { page.classList.toggle('on', show); onPageClass(); },
  };
}

test('生成頁在寬視窗直接使用分欄，預設顯示提示詞並啟用中英對照的寬屏預設', () => {
  const app = setup();
  assert.equal(app.page.classList.contains('stage-split'), true);
  assert.equal(app.tabs.hidden, false);
  assert.equal(app.prompt.hidden, false);
  assert.equal(app.tasks.hidden, true);
  assert.equal(app.comparison, true);
  app.showGen(false);
  assert.equal(app.comparison, false);
  app.showGen(true);
  assert.equal(app.comparison, true);
});

test('沒有頂列版面按鈕、收窄側欄樣式或版面儲存偏好', () => {
  assert.doesNotMatch(html, /stageLayouts|data-layout="(?:original|wide|compact)"/);
  assert.doesNotMatch(stage, /stageLayouts|stage-compact|genLayout/);
  assert.doesNotMatch(css, /stageLayouts|stage-compact/);
});

test('窄視窗自動回上下排法，拉寬後自動分欄；任務鍵可操作兩種排法', () => {
  const app = setup(false);
  assert.equal(app.page.classList.contains('stage-split'), false);
  assert.equal(app.tabs.hidden, true);
  assert.equal(app.comparison, false);
  app.tasksBtn.onclick();
  assert.equal(app.tasksBtn.getAttribute('aria-pressed'), 'false');
  app.resize(true);
  assert.equal(app.page.classList.contains('stage-split'), true);
  assert.equal(app.prompt.hidden, false);
  assert.equal(app.tasks.hidden, true);
  app.tasksBtn.onclick();
  assert.equal(app.prompt.hidden, true);
  assert.equal(app.tasks.hidden, false);
  app.resize(false);
  assert.equal(app.page.classList.contains('stage-split'), false);
  assert.equal(app.tabs.hidden, true);
  assert.equal(app.prompt.hidden, false);
  assert.equal(app.tasks.hidden, false);
  app.resize(true);
  assert.equal(app.page.classList.contains('stage-split'), true);
  assert.equal(app.tasks.hidden, false);
});

test('分欄重排既有提示詞卡所在的停靠區，隨機頁借用同一張卡', () => {
  assert.equal((html.match(/data-dock="compose"/g) || []).length, 1);
  assert.match(css, /stage-split[^\n]+data-zone=bottom[^\n]+data-zone=right[^\n]+\n\s+grid-area: r/);
  assert.match(read('ui/js/taglibpage.js'), /makeBorrower\(\[\$\('\[data-dock="compose"\]'\)\], \$\("#tlBorrowCompose"\)\)/);
});
