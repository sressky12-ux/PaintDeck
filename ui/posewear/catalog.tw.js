'use strict';
(() => {
  // Single source of truth for PoseWear's 12 reference collections,
  // filter metadata, studio slot routing, accent tokens, and shared DOM/storage helpers.
  const COLLECTIONS = [
    {
      id: 'pose',
      prefix: 'p:',
      label: '姿勢',
      title: '姿勢庫',
      file: 'poses.json',
      statKey: 'pose',
      slot: 'pose',
      accent: '#849dbb',
      filters: [['line', '系列'], ['cat', '分類'], ['ang', '角度']],
      suggestions: ['站姿', '坐姿', '回頭', '雙手抱頭', '可愛', '躺臥', '比心', '跪立'],
      keywords: 'pose sketch line 姿態 ポーズ',
    },
    {
      id: 'depth',
      prefix: 'd:',
      label: '深度姿勢',
      title: '深度姿勢',
      file: 'depths.json',
      statKey: 'depth',
      slot: 'pose',
      accent: '#9689ae',
      filters: [['line', '系列'], ['cat', '分類'], ['ang', '角度']],
      suggestions: ['站姿', '坐姿', '上半身', '全身', '俯拍', '側面', '可愛', '跪立'],
      keywords: 'depth 3d map 深度',
    },
    {
      id: 'costume',
      prefix: 'c:',
      label: '服裝',
      title: '服裝庫',
      file: 'costumes.json',
      statKey: 'cos',
      slot: 'garment',
      accent: '#be929a',
      filters: [['cat', '分類'], ['col', '顏色'], ['item', '單品']],
      suggestions: ['洋裝', '黑色', '泳裝', '針織', '蕾絲', '冬季', '牛仔', '高跟鞋'],
      keywords: 'costume outfit dress 服裝 穿搭 衣裝',
    },
    {
      id: 'anime',
      prefix: 'a:',
      label: '動畫服裝',
      title: '動畫服裝庫',
      file: 'anime.json',
      statKey: 'ani',
      slot: 'garment',
      accent: '#b08fad',
      filters: [['cat', '分類'], ['col', '顏色'], ['item', '單品']],
      suggestions: ['洋裝', '黑色', '泳裝', '針織', '蕾絲', '冬季', '牛仔', '制服'],
      keywords: 'anime costume outfit 動畫 二次元 アニメ衣裝',
    },
    {
      id: 'portrait',
      prefix: 'r:',
      label: '人像',
      title: '人像庫',
      file: 'portraits.json',
      statKey: 'por',
      slot: 'portrait',
      accent: '#c49a82',
      filters: [['sec', '型別'], ['len', '髮長'], ['st', '髮型']],
      suggestions: ['短髮', '波波', '狼尾', '劉海', '卷', '奶茶', '黑髮', '正臉'],
      keywords: 'portrait face model 人像 人物',
    },
    {
      id: 'expr',
      prefix: 'e:',
      label: '表情',
      title: '表情庫',
      file: 'expressions.json',
      statKey: 'exp',
      slot: 'expr',
      accent: '#a2778b',
      filters: [['emo', '情緒'], ['int', '強度']],
      suggestions: ['開心', '大笑', '憤怒', '害羞', '搞怪', '嚴肅'],
      keywords: 'expression emotion 表情',
    },
    {
      id: 'hair',
      prefix: 'h:',
      label: '髮型',
      title: '髮型庫',
      file: 'hair.json',
      statKey: 'hair',
      slot: 'extra',
      roleEn: 'Hairstyle',
      accent: '#968071',
      filters: [['cat', '分類']],
      suggestions: ['長髮', '雙馬尾', '劉海', '髮飾', '瞳色'],
      keywords: 'hairstyle hair 髮型 髪型',
    },
    {
      id: 'dyn',
      prefix: 'y:',
      label: '歷代服飾',
      title: '歷代服飾',
      file: 'dynasties.json',
      statKey: 'dyn',
      slot: 'garment',
      accent: '#ab7870',
      filters: [['era', '朝代'], ['ang', '角度']],
      suggestions: ['唐', '宋', '明', '曲裾', '齊胸'],
      keywords: 'dynasty historical hanfu 歷代 漢服 時代衣裝',
    },
    {
      id: 'scene',
      prefix: 's:',
      label: '場景',
      title: '場景庫',
      file: 'scenes.json',
      statKey: 'scene',
      slot: 'extra',
      roleEn: 'Scene',
      accent: '#88a48a',
      filters: [['cat', '分類'], ['ang', '機位']],
      suggestions: ['客廳', '庭院', '街道', '海岸'],
      keywords: 'scene background 場景 背景',
    },
    {
      id: 'light',
      prefix: 'l:',
      label: '光影',
      title: '光影庫',
      file: 'lights.json',
      statKey: 'light',
      slot: 'extra',
      roleEn: 'Lighting',
      accent: '#a2b6bf',
      filters: [['cat', '分類'], ['ang', '機位']],
      suggestions: ['倫勃朗', '窗光', '黃昏', '夜景'],
      keywords: 'lighting light 光影 布光 照明',
    },
    {
      id: 'prop',
      prefix: 't:',
      label: '道具',
      title: '道具庫',
      file: 'props.json',
      statKey: 'prop',
      slot: 'extra',
      roleEn: 'Prop',
      accent: '#739e9c',
      filters: [['cat', '分類'], ['ang', '視角']],
      suggestions: ['吉他', '油紙傘', '燈籠', '相機'],
      keywords: 'prop item 道具 小道具',
    },
    {
      id: 'furn',
      prefix: 'f:',
      label: '家具',
      title: '家具庫',
      file: 'furniture.json',
      statKey: 'furn',
      slot: 'extra',
      roleEn: 'Furniture',
      accent: '#95928e',
      filters: [['cat', '分類'], ['ang', '視角']],
      suggestions: ['餐椅', '沙發', '造型臺', '床榻'],
      keywords: 'furniture 家具',
    },
  ];

  const UTILITY_TABS = [
    { id: 'studio', title: '工作臺', cmdLabel: '創作工作臺', keywords: 'studio tryon generate 工作臺 試穿 生圖 スタジオ' },
    { id: 'fav', title: '我的收藏', cmdLabel: '我的收藏', keywords: 'favorite saved 收藏 お気に入り' },
    { id: 'recent', title: '最近瀏覽', cmdLabel: '最近瀏覽', keywords: 'recent history 最近 履歴' },
    { id: 'history', title: '生成記錄', cmdLabel: '生成記錄', keywords: 'generation history 記錄 生成履歴' },
  ];

  const TABS = [...COLLECTIONS.map(c => c.id), ...UTILITY_TABS.map(t => t.id)];
  const TNAME = Object.fromEntries([
    ...COLLECTIONS.map(c => [c.id, c.title]),
    ...UTILITY_TABS.map(t => [t.id, t.title]),
  ]);
  const PFX = Object.fromEntries(COLLECTIONS.map(c => [c.id, c.prefix]));
  const KT = Object.fromEntries(COLLECTIONS.map(c => [c.prefix[0], c.id]));
  const LABELS = Object.fromEntries(COLLECTIONS.map(c => [c.id, c.label]));
  const BOARD_LABELS = { ...LABELS, portrait: '人物' };
  const ACCENT = Object.fromEntries(COLLECTIONS.map(c => [c.id, c.accent]));
  const FDEF = {
    ...Object.fromEntries(COLLECTIONS.map(c => [c.id, c.filters])),
    fav: [['type', '型別']],
    recent: [['type', '型別']],
  };
  const SUGG = {
    ...Object.fromEntries(COLLECTIONS.map(c => [c.id, c.suggestions])),
    fav: [],
    recent: [],
  };
  const STUDIO_SLOT = Object.fromEntries(
    COLLECTIONS.filter(c => c.slot !== 'extra').map(c => [c.id, c.slot])
  );
  const GARMENT_TYPES = COLLECTIONS.filter(c => c.slot === 'garment').map(c => c.id);
  const OTHER_TYPES = COLLECTIONS.filter(c => c.slot === 'expr' || c.slot === 'extra').map(c => c.id);
  const MATERIAL_ROLES = Object.fromEntries(
    COLLECTIONS.filter(c => c.slot === 'extra').map(c => [c.id, [c.label, c.roleEn]])
  );

  const FLAB = {
    sec: '型別',
    len: '髮長',
    st: '髮型',
    line: '系列',
    cat: '分類',
    ang: '角度',
    col: '顏色',
    item: '單品',
    type: '型別',
    emo: '情緒',
    int: '強度',
    era: '朝代',
  };

  const COLS = {
    黑: 'black', 白: 'white', 紅: 'red', 粉: 'pink', 藍: 'blue', 藏青: 'navy',
    棕: 'brown', 米: 'beige', 象牙白: 'ivory', 灰: 'grey', 綠: 'green', 黃: 'yellow',
    紫: 'purple', 金: 'gold', 銀: 'silver', 卡其: 'khaki', 酒紅: 'burgundy', 橙: 'orange',
    奶油: 'cream', 薄荷: 'mint', 薰衣草: 'lavender', 橄欖: 'olive',
  };

  const COL_SWATCH = {
    黑: '#1c1c1e', 白: '#ffffff', 紅: '#d92d46', 粉: '#f2a5b8', 藍: '#3b7dd8', 藏青: '#223354',
    棕: '#80553a', 米: '#d8cab6', 象牙白: '#f5f1e6', 灰: '#8e8e93', 綠: '#478a5d', 黃: '#d8be6b',
    紫: '#8664b8', 金: '#b89e68', 銀: '#c0c4ca', 卡其: '#b5a27e', 酒紅: '#7c2237', 橙: '#df7a42',
    奶油: '#f3ebd8', 薄荷: '#8fd3be', 薰衣草: '#b8a5d6', 橄欖: '#687444',
  };

  const ITEMK = {
    洋裝: 'dress', 半身裙: 'skirt', 短褲: 'shorts', 長褲: 'trousers', 牛仔褲: 'jeans',
    大衣: 'coat', 夾克: 'jacket', 開襟衫: 'cardigan', 襯衫: 'blouse', 毛衣: 'sweater',
    細肩帶: 'camisole', 胸罩: 'bra', 泳衣: 'swimsuit', 靴子: 'boots', 高跟鞋: 'high heels',
    運動鞋: 'sneakers', 涼鞋: 'sandals', 褲襪: 'tights', 過膝襪: 'stockings',
  };

  // Shared lightweight utilities (zero external dependencies)
  const $ = (sel, root = document) => root.querySelector(sel);
  const $$ = (sel, root = document) => root.querySelectorAll(sel);
  const esc = s => String(s ?? '').replace(/[&<>"]/g, c => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;' }[c]));
  const readLS = key => { try { return JSON.parse(localStorage[key] || 'null'); } catch { return null; } };
  const writeLS = (key, value) => { try { localStorage[key] = JSON.stringify(value); } catch {} };
  const shuffle = list => {
    for (let i = list.length - 1; i > 0; i--) {
      const j = (Math.random() * (i + 1)) | 0;
      [list[i], list[j]] = [list[j], list[i]];
    }
    return list;
  };
  const TL = item => LABELS[item.type];
  const studioSlot = type => STUDIO_SLOT[type] || 'extra';

  window.PoseWearCatalog = {
    COLLECTIONS,
    UTILITY_TABS,
    TABS,
    TNAME,
    PFX,
    KT,
    LABELS,
    BOARD_LABELS,
    ACCENT,
    FDEF,
    FLAB,
    SUGG,
    STUDIO_SLOT,
    GARMENT_TYPES,
    OTHER_TYPES,
    MATERIAL_ROLES,
    COLS,
    COL_SWATCH,
    ITEMK,
    TL,
    studioSlot,
    $,
    $$,
    esc,
    readLS,
    writeLS,
    shuffle,
  };
})();
