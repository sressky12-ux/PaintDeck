'use strict';
(() => {
  const A = window.APP;
  const C = window.PoseWearCatalog;
  if (!A || !C) return;
  const {
    $, $$, esc, readLS: LS, writeLS: SV,
    BOARD_LABELS: boardLabels,
    GARMENT_TYPES: garmentTypes,
    OTHER_TYPES: otherTypes,
    MATERIAL_ROLES,
  } = C;
  const toast = A.toast;

  // ---------- Image Generation Providers ----------
  const { providers, relayPresets = [], generateImage, testConnection, nice } = window.PoseWearImageProviders;
  const PROV = { ...providers };
  const localEngine = document.documentElement.dataset.localEngine;
  const localPreset = document.documentElement.dataset.localPreset === '1';

  $('#cfLocalSetup').hidden = !!localEngine;
  if (localEngine) {
    const name = localEngine === 'comfyui' ? 'ComfyUI' : 'sd.cpp';
    PROV.local = { name, base: '', model: name, models: [] };
    const label = document.createElement('label');
    label.innerHTML =
      `<input type="radio" name="prov" value="local"><span>` +
      `<i class="lg local-lg"><svg viewBox="0 0 24 24" aria-hidden="true"><rect x="3" y="4" width="18" height="12" rx="2.5"/><path d="M8 20h8m-4-4v4"/></svg></i>` +
      `<b>${name}</b><small>本機引擎</small></span>`;
    $('#cfg .prov').append(label);
  }

  const configured = (settings = cfg) =>
    settings.prov === 'local'
      ? !!localEngine && (!localPreset || !!settings.checkpoint)
      : !!settings.key;

  const defaultConfig = {
    prov: localEngine && !localPreset ? 'local' : 'openai',
    base: '',
    key: '',
    model: '',
    field: 'image[]',
    jsonField: 'image',
    geminiAuth: 'google',
    sizeMode: 'pixels',
    responseFormat: '',
    proto: 'edits',
    proxy: false,
  };
  const storedConfig = LS('wbCfg');
  const cfg = { ...defaultConfig, ...(Object.hasOwn(PROV, storedConfig?.prov) ? storedConfig : {}) };

  // ---------- Presets & Studio State ----------
  const CHARS = [
    ['asia', '東亞女性', 'an adult East Asian woman in her mid-20s, long black hair, natural makeup, slim build', '一位二十多歲的成年東亞女性，黑色長髮，自然淡妝，身材纖細'],
    ['west', '歐美女性', 'an adult Caucasian woman in her late 20s, wavy light-brown hair, natural makeup, athletic build', '一位二十多歲的成年歐美女性，淺棕色波浪長髮，自然妝容，勻稱身材'],
    ['man', '男性模特', 'an adult East Asian man in his late 20s, short black hair, clean-shaven, tall and lean', '一位二十多歲的成年東亞男性，黑色短髮，乾淨面容，高瘦身材'],
    ['anime', '動漫角色', 'an adult anime-style girl, long silver hair, large expressive eyes, adult proportions, clean cel-shaded illustration', '一位成年動漫風格女性角色，銀色長髮，大眼睛，成人身材比例，乾淨的賽璐璐上色插畫'],
    ['custom', '自定義', '', ''],
  ];

  const STYLES = [
    ['keep', '照片質感', 'photorealistic, matching the original photo quality', '寫實攝影質感，與原照片畫質一致'],
    ['studio', '影棚大片', 'clean high-end fashion studio, soft key light, seamless light-grey backdrop, editorial lookbook photo', '高階時尚影棚，柔和主光，淺灰無縫背景，雜誌畫冊質感'],
    ['street', '城市街拍', 'candid city street-style photo, natural daylight, shallow depth of field', '城市街拍抓拍，自然日光，淺景深'],
    ['ecom', '電商白底', 'e-commerce product-model photo, pure white background, even lighting, full body', '電商模特圖，純白背景，均勻布光，全身構圖'],
    ['film', '膠片氛圍', '35mm film photograph, warm tones, subtle grain, golden hour light', '35mm 膠片攝影，暖色調，輕微顆粒，黃金時刻光線'],
    ['anime', '動漫插畫', 'high-quality anime illustration, clean line art, soft cel shading', '高質量動漫插畫，乾淨線稿，柔和賽璐璐上色'],
    ['magazine', '雜誌畫報', 'high-fashion editorial magazine photography, crisp studio lighting, refined color grading', '時尚雜誌畫報攝影，精緻布光，高階調色質感'],
    ['concept', '遊戲原畫', '2.5D stylized game concept art illustration, painterly brushwork, dramatic rim light, rich detail', '2.5D 遊戲原畫立繪，厚塗筆觸，戲劇性輪廓光，精緻細節'],
    ['sheet', '角色三檢視', 'character reference turnaround sheet on clean neutral backdrop showing front, side, and back views with consistent proportions and outfit details', '角色設定集三檢視，純色乾淨背景，同一角色的正面、側面與背面展示，比例與服飾細節完全一致'],
    ['manga', '黑白漫畫', 'Japanese monochrome manga illustration, crisp ink linework, halftone screentones, dramatic contrast', '日式黑白漫畫插畫，利落墨線，經典網點紙質感，高反差光影'],
    ['figurine', '3D 手辦', 'collectible matte vinyl designer figurine render, soft studio global illumination, clean miniature scale', '3D 潮玩手辦渲染，柔和全域性光照，細膩啞光質感'],
    ['cyber', '霓虹夜色', 'cinematic night street scene, cyan and magenta neon reflections on wet pavement, moody atmospheric depth', '賽博霓虹夜景，溼潤街道霓虹倒影，電影級冷暖反差氛圍'],
  ];

  const SHOTS = {
    auto: ['', ''],
    closeup: ['tight close-up portrait framing focused on face and expression', '面部特寫構圖，聚焦五官與神態'],
    half: ['medium close-up waist-up portrait framing', '半身肖像構圖，腰部以上取景'],
    cowboy: ['cowboy shot framed from mid-thigh up', '七分身構圖，大腿中部以上取景'],
    full: ['full-body framing showing head to shoes with clean headroom', '全身構圖，完整呈現頭頂至鞋履'],
    lens85: ['85mm portrait lens perspective with creamy shallow depth of field', '85mm 人像鏡頭透視，奶油般淺景深虛化'],
    lens35: ['35mm wide documentary lens capturing subject and surrounding environment', '35mm 紀實廣角鏡頭，兼顧人物與環境層次'],
    low: ['low-angle hero shot looking slightly upward for dynamic presence', '低機位仰拍視角，增強人物氣場與修長比例'],
    high: ['high-angle shot looking down from above with clear spatial depth', '高機位俯拍視角，強化畫面空間縱深'],
  };

  const DEFAULT_NEG = {
    en: 'malformed hands, extra fingers, fused limbs, distorted anatomy, watermark, text, logo, blurry, low quality',
    zh: '畸形手指、多餘肢體、人體比例失真、水印、文字、邊框、模糊、低畫質',
  };

  const ANG_EN = {
    正面: 'front view',
    斜側: 'three-quarter view',
    側面: 'side profile',
    俯拍: 'high-angle shot looking down',
    仰拍: 'low-angle shot looking up',
    背面: 'back view',
    下から: 'low angle',
  };

  const preferredMode = LS('wbMode');
  let autoMode = !preferredMode;

  const W = {
    mode: preferredMode || 'gen',
    persons: [],
    garments: [],
    poses: [],
    exprs: [],
    extraRefs: [],
    char: LS('wbChar') || 'asia',
    charTxt: LS('wbCharTxt') || '',
    style: LS('wbStyle') || 'keep',
    shot: LS('wbShot') || 'auto',
    bm: LS('wbBm') || 'each',
    pl: LS('wbPl') || 'en',
    keepBg: LS('wbKeepBg') ?? true,
    busy: null,
    dirty: false,
    autoPrompt: null,
    results: [],
    ri: 0,
    cmp: true,
    view: 'board',
  };

  const g0 = LS('wbSel') || {};
  const savedDraft = LS('wbDraft');
  if (savedDraft) {
    $('#wbExtra').value = savedDraft.extra || '';
    if ($('#wbNeg')) $('#wbNeg').value = savedDraft.neg || '';
    $('#wbN').value = savedDraft.count;
    $('#wbAR').value = savedDraft.ratio;
    W.dirty = savedDraft.prompt != null;
    W.autoPrompt = savedDraft.autoPrompt ?? null;
    if (W.dirty) $('#wbPrompt').value = savedDraft.prompt;
  }
  if ($('#wbShot') && Object.hasOwn(SHOTS, W.shot)) $('#wbShot').value = W.shot;

  function saveDraft() {
    SV('wbDraft', {
      prompt: W.dirty ? $('#wbPrompt').value : null,
      autoPrompt: W.dirty ? W.autoPrompt : null,
      extra: $('#wbExtra').value,
      neg: $('#wbNeg')?.value || '',
      count: $('#wbN').value,
      ratio: $('#wbAR').value,
    });
  }

  // ---------- Helpers ----------
  const modelOf = (settings = cfg) =>
    settings.prov === 'local' && localPreset
      ? settings.checkpoint
      : (settings.model || '').trim() || PROV[settings.prov].model;

  const provLabel = () =>
    configured()
      ? [PROV[cfg.prov].name, cfg.prov !== 'local' && modelOf()].filter(Boolean).join(' · ')
      : '';

  function configError(settings) {
    if (settings.prov === 'local') return localPreset && !settings.checkpoint ? '請先測試連線並選擇本機模型' : '';
    if (settings.prov === 'custom' && !settings.base) return '自定義中轉需要填寫 Base URL';
    if (settings.prov === 'custom' && settings.proto === 'chat' && settings.proxy) return '聊天生圖僅支援直連，請關閉本站代理。';
    if (!settings.base) return '';
    const allowHttp = settings.prov === 'custom';
    try {
      const u = new URL(settings.base);
      if ((u.protocol === 'https:' || (allowHttp && u.protocol === 'http:')) && !u.username && !u.password) return '';
    } catch {}
    return allowHttp
      ? 'Base URL 需填寫有效的 HTTP/HTTPS 地址，請勿在地址中包含賬號或密碼。'
      : 'Base URL 需填寫有效的 HTTPS 地址，請勿在地址中包含賬號或密碼。';
  }

  function loadImg(src) {
    return new Promise((resolve, reject) => {
      const img = new Image();
      if (/^https?:/.test(src)) img.crossOrigin = 'anonymous';
      img.onload = () => resolve(img);
      img.onerror = () => reject(Error('圖片讀取失敗'));
      img.src = src;
    });
  }

  async function toJpeg(src, max = 1536) {
    const img = await loadImg(src);
    let w = img.naturalWidth;
    let h = img.naturalHeight;
    const scale = Math.min(1, max / Math.max(w, h));
    w = Math.round(w * scale);
    h = Math.round(h * scale);
    const canvas = document.createElement('canvas');
    canvas.width = w;
    canvas.height = h;
    const ctx = canvas.getContext('2d');
    ctx.fillStyle = '#fff';
    ctx.fillRect(0, 0, w, h);
    ctx.drawImage(img, 0, 0, w, h);
    return new Promise(resolve => canvas.toBlob(blob => resolve({ blob, w, h }), 'image/jpeg', 0.92));
  }

  const libSrc = ref => {
    const it = A.ITEMS[ref.k];
    return it.angles ? it.angles[ref.ai ?? it.ai].i : it.i;
  };

  async function assetBlob(ref, signal) {
    if (ref.blob) return ref.blob;
    const src = ref.kind === 'portrait' ? A.ITEMS[ref.k].m : libSrc(ref);
    const resp = await fetch(src, { signal, referrerPolicy: A.ITEMS[ref.k].ref || '' });
    if (!resp.ok) throw Error(`素材下載失敗（${resp.status}）`);
    const url = URL.createObjectURL(await resp.blob());
    try {
      return (await toJpeg(url, ref.kind === 'portrait' ? 1536 : 1280)).blob;
    } finally {
      URL.revokeObjectURL(url);
    }
  }

  const isGen = () => W.mode === 'gen';
  const hasPerson = () => W.persons.length > 0;
  const allSelectedCount = () => W.persons.length + W.garments.length + W.poses.length + W.exprs.length + W.extraRefs.length;
  const refType = ref => ref?.type || A.ITEMS[ref?.k]?.type || 'other';
  const extraRank = ref => ({ hair: 0, scene: 1 }[refType(ref)] ?? 2);
  const orderedExtraRefs = refs => [...(refs || [])].sort((a, b) => extraRank(a) - extraRank(b));
  const HAIR_SCENE_LIMIT = 2;

  // ---------- Prompt Composition ----------
  // Line art and depth maps represent the same pose only when sharing the same camera angle.
  function poseGroups(poses) {
    const groups = [];
    for (const ref of poses) {
      const item = ref.k ? A.ITEMS[ref.k] : null;
      if (!item) { groups.push([ref]); continue; }
      const mate = A.poseCounterpart(item, ref.ai ?? item.ai);
      const partner = mate && groups.find(group => {
        const first = group[0];
        return group.length === 1 && first.k === mate.item.k && (first.ai ?? mate.item.ai) === mate.angle;
      });
      if (partner) partner.push(ref);
      else groups.push([ref]);
    }
    return groups;
  }

  function poseDesc(ref, en) {
    const it = A.ITEMS[ref.k];
    if (!it) return '';
    const angle = it.angles[ref.ai ?? it.ai];
    const isTwoPerson = /2人|雙人/.test(it.line);
    if (en) {
      return `${it.en} (${it.lineEn}, ${ANG_EN[angle.zh] || angle.en || angle.zh})` +
        (isTwoPerson ? ' — a two-person pose: match the number of people and their relative positions' : '');
    }
    return `${it.zh}（${it.line}，${angle.zh}）` +
      (isTwoPerson ? '——雙人姿勢，人數與相對位置需與參考圖一致' : '');
  }

  function poseInstructions(groups, poseNumbers, en, sheet) {
    const roleOf = ref => {
      const item = ref.k ? A.ITEMS[ref.k] : null;
      const kind = !item
        ? (en ? 'pose reference' : '姿勢參考圖')
        : item.type === 'depth'
          ? (en ? 'depth map' : '深度圖')
          : (en ? 'pose sketch' : '姿勢線稿');
      return en ? `${poseNumbers.get(ref)} (${kind})` : `${poseNumbers.get(ref)}（${kind}）`;
    };
    const details = groups.map((group, idx) => {
      const refs = group.map(roleOf).join(en ? ' + ' : '＋');
      const desc = poseDesc(group[0], en);
      const body = desc
        ? refs + (group.length === 2
            ? (en ? ' together show the same pose and camera angle: ' : '對應同一動作和機位：')
            : (en ? ': ' : '：')) + desc
        : refs;
      return (sheet ? `(${idx + 1}) ` : '') + body;
    });
    const prefix = en
      ? (sheet ? `Pose: draw ${groups.length} panels in one image, one per pose, with the same subject and outfit, even spacing and no text. ` : 'Pose: ')
      : (sheet ? `姿勢：在同一張圖中畫 ${groups.length} 格，每格對應一個姿勢，人物與服裝保持一致，均勻留白，不寫文字。` : '姿勢：');
    const types = new Set(groups.flat().map(ref => (ref.k ? A.ITEMS[ref.k]?.type : 'custom')));
    const guides = [];
    if (types.has('pose')) {
      guides.push(en ? 'Use the sketch for body posture, weight and limb placement. Omit its guide lines.' : '按線稿還原身體姿態、重心和四肢位置，省略輔助線。');
    }
    if (types.has('depth')) {
      guides.push(en ? 'Use the depth map for near/far relationships and occlusion. Render natural colors and lighting.' : '按深度圖還原肢體前後關係和遮擋，成圖使用自然色彩與光照。');
    }
    if (types.has('custom')) {
      guides.push(en ? 'Match the body posture, weight, orientation and limb placement from the uploaded pose reference image.' : '按上傳的姿勢參考圖還原身體姿態、重心、朝向和四肢位置。');
    }
    return prefix + details.join(en ? '; ' : '；') + (en ? '. ' : '。') + guides.join(en ? ' ' : '');
  }

  function compose(poseSet, state = W) {
    const en = state.pl === 'en';
    const P = state.persons.length;
    const G = state.garments.length;
    const ps = poseSet || state.poses;
    const groups = poseGroups(ps);
    const np = groups.length;
    const sheet = np > 1 && state.bm === 'sheet';
    const style = STYLES.find(s => s[0] === state.style) || STYLES[0];
    const shotEntry = SHOTS[state.shot || 'auto'] || SHOTS.auto;
    const shotText = shotEntry[en ? 0 : 1];
    const ch = CHARS.find(c => c[0] === state.char) || CHARS[0];
    const baseExtra = state.extra ?? $('#wbExtra').value.trim();
    const noteExtra = state === W ? (window.PoseWearCanvas?.linkedNotesText?.() || '') : '';
    const extra = [baseExtra, noteExtra].filter(Boolean).join('\n');
    const neg = state.neg ?? ($('#wbNeg')?.value || '').trim();
    const garmentItems = state.garments.map(g => g.kind === 'lib' && A.ITEMS[g.k]).filter(Boolean);

    let seq = 0;
    const rangeLabel = count => {
      if (!count) return null;
      const start = seq + 1;
      const end = seq + count;
      seq = end;
      if (start === end) return en ? `image ${start}` : `第 ${start} 張`;
      return en ? `images ${start}–${end}` : `第 ${start}–${end} 張`;
    };

    const E = state.exprs.length;
    const exprItem = E ? A.ITEMS[state.exprs[0].k] : null;
    const rP = rangeLabel(P);
    const rG = rangeLabel(G);
    const poseNumbers = new Map(ps.map(ref => [ref, rangeLabel(1)]));
    const rE = rangeLabel(E);

    const orderedExtras = orderedExtraRefs(state.extraRefs);
    const materials = orderedExtras.map(ref => {
      const it = ref.k ? A.ITEMS[ref.k] : null;
      const type = refType(ref);
      const image = rangeLabel(1);
      const desc = it ? A.prompt({ ...it, ai: ref.ai ?? it.ai }, state.pl) : '';
      if (type === 'hair') {
        return en
          ? `Hairstyle: use ${image} as the hairstyle reference${desc ? ` (${desc})` : ''}. Recreate its shape, length, parting, bangs, texture and color; apply it naturally. Change only the hair, preserving the subject's face, identity, expression and all other features.`
          : `髮型：按${image}作為髮型參考${desc ? `（${desc}）` : ''}，準確還原髮型輪廓、長度、分縫、劉海、質感與顏色，並自然地呈現在人物頭上。只改變髮型，保留人物面部、身份、表情及其他特徵。`;
      }
      if (type === 'scene') {
        return en
          ? `Scene: use ${image} as the environment reference${desc ? ` (${desc})` : ''}. Recreate its setting, background, spatial layout, palette and lighting. Preserve the subject, outfit, hairstyle and pose.`
          : `場景：按${image}作為環境參考${desc ? `（${desc}）` : ''}，還原其環境、背景、空間佈局、色調與光線。保留人物、服裝、髮型與姿勢。`;
      }
      const role = (MATERIAL_ROLES[type] || ['參考素材', 'Reference'])[en ? 1 : 0];
      return en ? `${role} (${image}): ${desc}` : `${role}（${image}）：${desc}`;
    });

    if (!(P || G || np || E)) {
      if (state.mode === 'gen' && state.char === 'custom' && state.charTxt.trim()) materials.unshift(state.charTxt.trim());
      if (!materials.length) return [extra, neg ? (en ? 'Avoid: ' + neg : '避免：' + neg) : ''].filter(Boolean).join('\n');
      if (state.dirtyStyle) materials.push(style[en ? 2 : 3]);
      if (shotText) materials.push(en ? `Camera: ${shotText}.` : `鏡頭：${shotText}。`);
      if (extra) materials.push(extra);
      if (neg) materials.push(en ? `Avoid: ${neg}` : `避免：${neg}`);
      return materials.join('\n');
    }

    const tryon = P && G && state.mode === 'tryon';
    const keepBackground = tryon && state.keepBg && !orderedExtras.some(ref => ['scene', 'light'].includes(refType(ref)));
    const hasHairRef = orderedExtras.some(ref => refType(ref) === 'hair');
    const lines = [];

    if (en) {
      lines.push(
        P
          ? `Fashion ${tryon ? 'virtual try-on' : 'image generation'} using reference images. ${rP} ${P > 1 ? 'show' : 'shows'} the person (same individual)${G ? `; ${rG} ${G > 1 ? 'show' : 'shows'} the outfit${G > 1 ? ' pieces (top and bottom)' : ''} on an invisible mannequin` : ''}.`
          : `Fashion image generation from reference images.${G ? ` ${rG} ${G > 1 ? 'show' : 'shows'} the outfit on an invisible mannequin.` : ''}`
      );
      lines.push(
        P
          ? `Subject: the person from the photo. Preserve their face, identity, ${hasHairRef ? '' : 'hairstyle, '}skin tone and body proportions exactly; they must stay recognisably the same adult.`
          : `Subject: ${(state.char === 'custom' ? state.charTxt : ch[2]) || ch[2] || 'an adult model'}. Always an adult with adult proportions.`
      );
      if (G) {
        const garmentText = garmentItems.length
          ? ': ' + garmentItems.map(x => x.en.replace(/^[^,]*outfit,\s*/, '')).join('; ')
          : '';
        lines.push(`Outfit: dress the subject in the complete outfit from ${rG}, reproducing every garment faithfully — cut, color, fabric, pattern, layering, shoes and accessories${garmentText}. Replace the original clothing entirely. Never draw the mannequin or a blank body.`);
      }
      if (np) lines.push(poseInstructions(groups, poseNumbers, true, sheet));
      else if (P) lines.push('Pose: keep the original pose, framing and camera angle.');
      if (E && exprItem) {
        lines.push(`Expression: ${rE} shows the target expression (${exprItem.en}). Transfer the expression only.${P ? ' Preserve the facial features and identity from the person photo.' : ''}`);
      }
      lines.push(...materials);
      if (shotText) lines.push(`Camera: ${shotText}.`);
      lines.push(`Look: ${keepBackground ? 'keep the original background and lighting of the photo; ' : ''}${style[2]}.${G ? ' Natural fabric drape with realistic folds and shadows.' : ''} High detail. No text, no watermark, no borders.`);
      if (extra) lines.push('Additional: ' + extra);
      if (neg) lines.push('Avoid: ' + neg);
    } else {
      lines.push(
        P
          ? `時尚${tryon ? '虛擬試穿' : '生圖'}，使用參考圖。${rP}是人物照片（同一人）${G ? `；${rG}是放在隱形人臺上的服裝${G > 1 ? '（上裝與下裝）' : ''}` : ''}。`
          : `根據參考圖進行時尚生圖。${G ? `${rG}是放在隱形人臺上的服裝。` : ''}`
      );
      lines.push(
        P
          ? `人物：照片中的人。嚴格保留其面部、身份特徵、${hasHairRef ? '' : '髮型、'}膚色與身材比例，必須一眼認出是同一位成年人。`
          : `人物：${(state.char === 'custom' ? state.charTxt : ch[3]) || ch[3] || '一位成年模特'}。始終為成年人比例。`
      );
      if (G) {
        const garmentText = garmentItems.length
          ? '：' + garmentItems.map(x => x.zh.replace(/[。.]$/, '')).join('；')
          : '';
        lines.push(`服裝：為人物換上${rG}中的整套服裝，準確還原版型、顏色、面料、圖案、疊穿、鞋襪與配飾${garmentText}。完全替換原有衣物，不要畫出人臺或空白身體。`);
      }
      if (np) lines.push(poseInstructions(groups, poseNumbers, false, sheet));
      else if (P) lines.push('姿勢：保持原照片的姿勢、構圖和拍攝角度。');
      if (E && exprItem) {
        lines.push(`表情：${rE} 展示目標表情（${exprItem.zh}）。只遷移神態。${P ? '保留人物照片中的五官、臉型和身份。' : ''}`);
      }
      lines.push(...materials);
      if (shotText) lines.push(`鏡頭：${shotText}。`);
      lines.push(`畫面：${keepBackground ? '保留原照片的背景與光線；' : ''}${style[3]}。${G ? '衣物垂墜自然，褶皺陰影真實。' : ''}高細節。不要文字、水印或邊框。`);
      if (extra) lines.push('補充：' + extra);
      if (neg) lines.push('避免：' + neg);
    }
    return lines.join('\n');
  }

  function promptLineKey(line) {
    const s = line.trim();
    if (!s) return '';
    if (/^(時尚|根據參考圖|Fashion )/.test(s)) return '__lead__';
    const m = s.match(/^([^：:\n]{1,24})[：:]/);
    return m ? m[1].trim() : '';
  }

  function mergeEditedPrompt(current, prevAuto, nextAuto) {
    if (nextAuto === prevAuto) return current;
    if (!current.trim()) return nextAuto;
    if (prevAuto && current.includes(prevAuto)) {
      return current.replace(prevAuto, () => nextAuto).replace(/^\n+|\n+$/g, '').replace(/\n{3,}/g, '\n\n');
    }
    if (!prevAuto) {
      return nextAuto ? `${nextAuto}\n${current}` : current;
    }

    const prevLines = prevAuto.split('\n').filter(Boolean);
    const nextLines = nextAuto ? nextAuto.split('\n').filter(Boolean) : [];
    const curLines = current.split('\n');
    const prevSet = new Set(prevLines);
    const indexBySlot = lines => {
      const counts = new Map();
      const map = new Map();
      const slots = [];
      for (const line of lines) {
        const base = promptLineKey(line);
        let slot = '';
        if (base) {
          const n = counts.get(base) || 0;
          counts.set(base, n + 1);
          slot = `${base}#${n}`;
          map.set(slot, line);
        }
        slots.push(slot);
      }
      return { map, slots };
    };
    const prev = indexBySlot(prevLines);
    const next = indexBySlot(nextLines);
    const curCounts = new Map();
    const curEntries = curLines.map(line => {
      const s = line.trim();
      const base = promptLineKey(s);
      let slot = '';
      if (base) {
        const n = curCounts.get(base) || 0;
        curCounts.set(base, n + 1);
        slot = `${base}#${n}`;
      }
      return { s, slot };
    });

    const sharesAutoStructure = curEntries.some(({ s, slot }) =>
      Boolean(s && (prevSet.has(s) || (slot && prev.map.has(slot))))
    );

    if (!sharesAutoStructure) {
      return current;
    }

    const userOverrides = new Map();
    const customLines = [];
    for (const { s, slot } of curEntries) {
      if (!s || prevSet.has(s)) continue;
      if (slot && prev.map.has(slot)) {
        if (next.map.has(slot) && next.map.get(slot) === prev.map.get(slot)) {
          userOverrides.set(slot, s);
        }
        continue;
      }
      customLines.push(s);
    }

    const mergedAuto = nextLines.map((line, i) => {
      const slot = next.slots[i];
      return slot && userOverrides.has(slot) ? userOverrides.get(slot) : line;
    });
    return [...mergedAuto, ...customLines].join('\n');
  }

  function reprompt(force) {
    if (force || !W.dirty) {
      const nextAuto = compose();
      $('#wbPrompt').value = nextAuto;
      W.autoPrompt = nextAuto;
      W.dirty = false;
      return;
    }
    if (!initialized || W.autoPrompt == null) return;
    const nextAuto = compose();
    if (nextAuto === W.autoPrompt) return;
    const current = $('#wbPrompt').value;
    const merged = mergeEditedPrompt(current, W.autoPrompt, nextAuto);
    $('#wbPrompt').value = merged;
    W.autoPrompt = nextAuto;
    if (merged === nextAuto) W.dirty = false;
    saveDraft();
  }

  // ---------- Board & Slot Rendering ----------
  const typeButton = (type, attr) => `<button type="button" ${attr}="${type}">${boardLabels[type]}</button>`;
  const extraAccordionTypes = otherTypes.filter(type => type !== 'hair' && type !== 'scene');
  $('#wbOtherTypes').innerHTML = extraAccordionTypes.map(type => typeButton(type, 'data-pick')).join('');

  const thumbnail = (ref, it) => ref.url || (it.angles ? A.ath(it.angles[ref.ai ?? it.ai].t) : A.thumb(it));

  function pickRow(ref, slot, index) {
    const it = ref.k ? A.ITEMS[ref.k] : null;
    const type = it?.type || ref.type || slot;
    const name = it ? A.title(it) : ref.name || '自定義圖片';
    const angle = it?.angles?.[ref.ai ?? it.ai];
    const sub = it ? `<span>${boardLabels[type]}</span> · ${esc(it.no || it.id)}` : '本地上傳';
    const views = angle
      ? `<select data-ang="${index}" data-slot="${slot}" aria-label="角度">${it.angles.map((a, i) => `<option value="${i}" ${a === angle ? 'selected' : ''}>${esc(a.zh)}</option>`).join('')}</select>`
      : '';
    return `<div class="pick ${slot}" data-type="${type}"><img src="${esc(thumbnail(ref, it))}" alt=""${it?.ref ? ` referrerpolicy="${esc(it.ref)}"` : ''}><div><b>${esc(name)}</b><small>${sub}</small></div>${views}<button type="button" class="rmx" data-rm="${slot}" data-i="${index}" aria-label="移除" title="移除">×</button></div>`;
  }

  function renderHairScene() {
    for (const [type, id, emptyLabel] of [
      ['hair', '#wbHair', '選擇髮型'],
      ['scene', '#wbScene', '選擇場景'],
    ]) {
      const box = $(id);
      if (!box) continue;
      const rows = W.extraRefs
        .map((ref, realIdx) => (refType(ref) === type ? pickRow(ref, 'other', realIdx) : ''))
        .filter(Boolean);
      box.innerHTML = rows.length
        ? rows.join('')
        : `<button class="empty0" data-pick="${type}"><span><b>${emptyLabel}</b></span></button>`;
    }
  }

  function renderOther() {
    const otherEntries = W.extraRefs
      .map((ref, realIdx) => ({ ref, realIdx }))
      .filter(({ ref }) => !['hair', 'scene'].includes(refType(ref)));
    const refs = [...W.exprs, ...otherEntries.map(x => x.ref)];
    $('#wbOtherPreview').innerHTML = refs
      .slice(0, 3)
      .map(ref => {
        const it = ref.k ? A.ITEMS[ref.k] : null;
        const type = refType(ref);
        const title = it ? A.title(it) : ref.name || '自定義圖片';
        return `<img data-type="${type}" src="${esc(thumbnail(ref, it))}" alt="" title="${esc(title)}"${it?.ref ? ` referrerpolicy="${esc(it.ref)}"` : ''}>`;
      })
      .join('');
    const count = $('#wbOtherCount');
    count.hidden = !refs.length;
    count.textContent = refs.length || '';
    $('#wbEx').innerHTML = W.exprs.map((ref, i) => pickRow(ref, 'expr', i)).join('');
    $('#wbOtherRefs').innerHTML = otherEntries.map(({ ref, realIdx }) => pickRow(ref, 'other', realIdx)).join('');
  }

  let exampleRefs = [];

  function syncCanvasView() {
    const hasOut = W.results.length > 0;
    const sw = $('#wbCanvasSwitch');
    if (sw) {
      sw.hidden = !hasOut;
      sw.querySelectorAll('[data-cv]').forEach(b => {
        const on = b.dataset.cv === W.view;
        b.classList.toggle('on', on);
        b.setAttribute('aria-pressed', String(on));
      });
    }
    const showResult = hasOut && W.view === 'result';
    $('#wbPh0').hidden = showResult;
    $('#wbCmp').hidden = !showResult;
    $('#wbRes').hidden = !showResult || W.results.length < 2;
    $('#wbOutAct').hidden = !showResult;
    const sent = $('#wbSentD');
    if (sent) sent.hidden = !showResult || !W.results[W.ri]?.prompt;
    const hideBoardExport = showResult || !allSelectedCount();
    const exportBtn = $('#wbExportBoard');
    if (exportBtn) exportBtn.hidden = hideBoardExport;
    const copyBoardBtn = $('#wbCopyBoard');
    if (copyBoardBtn) copyBoardBtn.hidden = hideBoardExport;
  }

  const ru = new Map();
  const U = blob => {
    if (!ru.has(blob)) ru.set(blob, URL.createObjectURL(blob));
    return ru.get(blob);
  };

  function setResults(records) {
    const visible = new Set(records.flatMap(r => [r.before, r.after]));
    for (const [blob, url] of ru) {
      if (visible.has(blob)) continue;
      URL.revokeObjectURL(url);
      ru.delete(blob);
    }
    W.results = records;
  }

  function chosenBoardRefs() {
    return [
      ...W.persons.map(ref => ['portrait', ref]),
      ...W.garments.map(ref => ['costume', ref]),
      ...W.poses.map(ref => ['pose', ref]),
      ...W.exprs.map(ref => ['expr', ref]),
      ...orderedExtraRefs(W.extraRefs).map(ref => [refType(ref), ref]),
    ];
  }

  function canvasBoardItems(example) {
    const raw = example
      ? exampleRefs.map((it, i) => ({ slot: 'sample', slotIdx: i, type: it.type, ref: libItem(it) }))
      : [
          ...W.persons.map((ref, i) => ({ slot: 'person', slotIdx: i, type: 'portrait', ref })),
          ...W.garments.map((ref, i) => ({ slot: 'costume', slotIdx: i, type: 'costume', ref })),
          ...W.poses.map((ref, i) => ({ slot: 'pose', slotIdx: i, type: 'pose', ref })),
          ...W.exprs.map((ref, i) => ({ slot: 'expr', slotIdx: i, type: 'expr', ref })),
          ...W.extraRefs.map((ref, i) => ({ slot: 'other', slotIdx: i, type: refType(ref), ref })),
        ];
    const seen = new Map();
    return raw.map(({ slot, slotIdx, type, ref }) => {
      const item = ref.k ? A.ITEMS[ref.k] : null;
      const material = item?.type || ref.type || type;
      const baseId = `${slot}:${ref.k || ref.url || slotIdx}`;
      const dup = seen.get(baseId) || 0;
      seen.set(baseId, dup + 1);
      const id = dup ? `${baseId}#${dup}` : baseId;
      return {
        id,
        slot,
        slotIdx,
        type,
        material,
        ref,
        item,
        src: thumbnail(ref, item),
        label: item ? A.title(item) : ref.name || boardLabels[material] || boardLabels[type],
        angle: !example && item?.angles?.[ref.ai ?? item.ai]?.zh,
        roleLabel: boardLabels[material] || boardLabels[type] || '',
      };
    });
  }

  function paintBoard() {
    const hasOut = W.results.length > 0;
    const output = hasOut && W.view === 'result';
    const chosen = chosenBoardRefs();
    const example = !chosen.length;
    syncCanvasView();
    $('#wbCanvasTitle').textContent = output ? '生成結果' : example && exampleRefs.length ? '搭配示例' : '參考畫板';
    const ratio = $('#wbAR').value;
    $('#wbCanvasRatio').textContent = !output && ratio !== 'auto' ? ratio : '';
    if (output) return;

    const entries = canvasBoardItems(example);
    if (window.PoseWearCanvas) {
      const results = W.results.map((r, index) => ({
        index,
        url: U(r.after),
        prov: r.prov,
        model: r.model,
        label: r.label,
        hasBefore: !!r.before,
      }));
      window.PoseWearCanvas.sync({ refs: entries, results, sample: example });
    } else {
      const cards = $('#wbBoardCards');
      cards.classList.toggle('sample', example);
      cards.classList.toggle('many', entries.length > 3);
      cards.innerHTML = entries
        .map((entry, idx) => {
          const idxBadge = example ? '' : `<i class="board-idx" aria-hidden="true">${idx + 1}</i>`;
          const angBadge = entry.angle ? `<em class="board-ang">${esc(entry.angle)}</em>` : '';
          return `<button class="board-card" data-pick="${entry.material}" data-type="${entry.material}"${entry.item ? ` data-pk-key="${esc(entry.item.k)}"` : ''} title="${esc(entry.label)}">${idxBadge}<img src="${esc(entry.src)}" alt="${esc(entry.label)}"${entry.item?.ref ? ` referrerpolicy="${esc(entry.item.ref)}"` : ''}>${angBadge}<span>${entry.roleLabel}</span></button>`;
        })
        .join('');
    }

    const showActions = example && entries.length > 0;
    if ($('#wbBoardActions')) $('#wbBoardActions').hidden = !showActions;
    $('#wbExample').hidden = !showActions;
    if ($('#wbShuffle')) $('#wbShuffle').hidden = !showActions;
  }

  async function exportBoardPng(opts = {}) {
    const chosen = chosenBoardRefs();
    if (!chosen.length || !window.PoseWearBoardExport) return null;
    const btn = $('#wbExportBoard');
    if (btn) btn.disabled = true;
    try {
      const { blob, extSkipped, now } = await window.PoseWearBoardExport.renderPng(chosen, {
        app: A,
        aspectRatio: $('#wbAR').value,
        promptText: $('#wbPrompt')?.value || '',
      });
      if (!blob) throw Error('PNG 匯出失敗');
      if (opts.download !== false && window.X?.dl) {
        window.X.dl(blob, `posewear-board-${stamp(now)}.png`);
        toast(extSkipped ? '已匯出參考拼圖 PNG（外鏈圖已標出）' : '已匯出參考拼圖 PNG');
      }
      return blob;
    } catch {
      toast('匯出參考拼圖失敗，請重試');
      return null;
    } finally {
      if (btn) btn.disabled = false;
    }
  }
  $('#wbExportBoard')?.addEventListener('click', () => exportBoardPng());

  async function copyBoardPng() {
    const chosen = chosenBoardRefs();
    if (!chosen.length || !window.PoseWearBoardExport) return false;
    const btn = $('#wbCopyBoard');
    if (btn) btn.disabled = true;
    try {
      const { blob, extSkipped } = await window.PoseWearBoardExport.renderPng(chosen, {
        app: A,
        aspectRatio: $('#wbAR').value,
        promptText: $('#wbPrompt')?.value || '',
      });
      if (!blob) throw Error('PNG render failed');
      if (!navigator.clipboard?.write || typeof ClipboardItem === 'undefined') throw Error('clipboard');
      await navigator.clipboard.write([new ClipboardItem({ 'image/png': blob })]);
      toast(extSkipped ? '參考拼圖已複製到剪貼簿（外鏈圖已標出）' : '參考拼圖已複製到剪貼簿');
      return true;
    } catch {
      toast('當前瀏覽器不支援複製圖片，請點選「匯出拼圖」儲存');
      return false;
    } finally {
      if (btn) btn.disabled = false;
    }
  }
  $('#wbCopyBoard')?.addEventListener('click', () => copyBoardPng());

  async function loadExample(randomize = false) {
    if (!randomize && exampleRefs.length) return;
    const types = ['portrait', 'costume', 'pose'];
    const groups = await Promise.allSettled(types.map(A.load));
    const prevKeys = new Set(exampleRefs.map(it => it.k));
    exampleRefs = groups.flatMap(result => {
      if (result.status !== 'fulfilled') return [];
      const pool = result.value.filter(it => !it.a);
      if (!pool.length) return [];
      if (!randomize) return [pool[0]];
      const fresh = pool.filter(it => !prevKeys.has(it.k));
      const pickFrom = fresh.length ? fresh : pool;
      return [pickFrom[(Math.random() * pickFrom.length) | 0]];
    });
    paintBoard();
    if (randomize && !matchMedia('(prefers-reduced-motion: reduce)').matches) {
      $$('#wbBoardCards .board-card').forEach((card, i) =>
        card.animate([{ opacity: 0, scale: 0.94 }, { opacity: 1, scale: 1 }], {
          duration: 320,
          delay: i * 50,
          easing: 'cubic-bezier(.16,1,.3,1)',
        })
      );
    }
  }

  $('#wbShuffle')?.addEventListener('click', () => loadExample(true));
  $('#wbCanvasSwitch')?.addEventListener('click', e => {
    const b = e.target.closest('[data-cv]');
    if (!b || !W.results.length) return;
    W.view = b.dataset.cv;
    paintBoard();
    if (W.view === 'board' && !allSelectedCount()) loadExample();
  });
  $('#wbClearAll')?.addEventListener('click', () => {
    if (!allSelectedCount()) return;
    const snap = {
      persons: W.persons.slice(),
      garments: W.garments.slice(),
      poses: W.poses.slice(),
      exprs: W.exprs.slice(),
      extraRefs: W.extraRefs.slice(),
      dirty: W.dirty,
      autoPrompt: W.autoPrompt,
      prompt: $('#wbPrompt').value,
      view: W.view,
    };
    W.persons = [];
    W.garments = [];
    W.poses = [];
    W.exprs = [];
    W.extraRefs = [];
    W.dirty = false;
    W.autoPrompt = '';
    W.view = 'board';
    window.PoseWearCanvas?.clearLayout();
    saveDraft();
    render();
    loadExample();
    toast('已清空素材', () => {
      W.persons = snap.persons;
      W.garments = snap.garments;
      W.poses = snap.poses;
      W.exprs = snap.exprs;
      W.extraRefs = snap.extraRefs;
      W.dirty = snap.dirty;
      W.autoPrompt = snap.autoPrompt;
      W.view = snap.view;
      render();
      if (snap.dirty) $('#wbPrompt').value = snap.prompt;
      saveDraft();
    });
  });
  $('#wbExample').onclick = async () => {
    const button = $('#wbExample');
    button.disabled = true;
    try {
      await setSel({
        portrait: exampleRefs.filter(it => it.type === 'portrait'),
        garment: exampleRefs.filter(it => it.type === 'costume'),
        pose: exampleRefs.filter(it => it.type === 'pose'),
      });
      window.PoseWearCanvas?.fitToView(true);
    } catch {
      toast('素材未能載入，請重試');
    } finally {
      button.disabled = false;
    }
  };

  let preparingUploads = 0;
  function missingRequirements() {
    if (preparingUploads) return ['等待參考圖處理完成'];
    const ready =
      allSelectedCount() ||
      $('#wbExtra').value.trim() ||
      (window.PoseWearCanvas?.linkedNotesText?.() || '') ||
      (W.dirty && $('#wbPrompt').value.trim()) ||
      (isGen() && W.char === 'custom' && W.charTxt.trim());
    return ready ? [] : ['選擇素材或輸入提示詞'];
  }

  function updateStart() {
    const need = missingRequirements();
    const button = $('#wbGo');
    button.disabled = !!need.length;
    button.title = need.length ? '請先' + need.join('、') : '';
    window.PoseWearCanvas?.syncMeta?.();
    return need;
  }

  function setMode(mode) {
    autoMode = false;
    W.mode = mode;
    SV('wbMode', mode);
    if (mode === 'gen' && W.style === 'keep') W.style = 'studio';
    if (mode === 'tryon' && W.style === 'studio' && !W.dirtyStyle) W.style = 'keep';
  }

  const nJobs = () => (W.bm === 'each' ? Math.max(1, poseGroups(W.poses).length) : 1) * (+$('#wbN').value || 1);

  // Keep the native values shared by drafts, recipes, the canvas and generation.
  function optionButtons(group, select, label) {
    group.innerHTML = [...select.options].map(({ value }) =>
      `<button type="button" data-value="${value}">${label(value)}</button>`
    ).join('');
    group.onclick = event => {
      const button = event.target.closest('[data-value]');
      if (!button || select.value === button.dataset.value) return;
      select.value = button.dataset.value;
      select.dispatchEvent(new Event('change', { bubbles: true }));
    };
    return () => {
      for (const button of group.children) {
        const selected = button.dataset.value === select.value;
        button.setAttribute('aria-pressed', selected);
        button.classList.toggle('on', selected);
      }
    };
  }

  const syncCounts = optionButtons($('#wbCounts'), $('#wbN'), value => value);
  const syncRatios = optionButtons($('#wbRatios'), $('#wbAR'), value => {
    let shape = '<path d="M3 9V4h5m8 0h5v5M3 15v5h5m8 0h5v-5M12 8l1 3 3 1-3 1-1 3-1-3-3-1 3-1Z"/>';
    if (value !== 'auto') {
      const [w, h] = value.split(':').map(Number);
      const scale = 19 / Math.max(w, h);
      shape = `<rect x="${12-w*scale/2}" y="${12-h*scale/2}" width="${w*scale}" height="${h*scale}" rx="2"/>`;
    }
    return `<svg class="wb-icon" viewBox="0 0 24 24" aria-hidden="true">${shape}</svg>${value === 'auto' ? '自動' : value}`;
  });

  const styles = $('#wbStyles');
  if (styles.dataset.sprite) {
    styles.style.setProperty('--style-sprite', `url("${new URL(styles.dataset.sprite, document.baseURI).pathname}")`);
  }
  const featured = ['keep', 'studio', 'street', 'film', 'anime', 'cyber'];
  const presets = [...featured, ...STYLES.map(([id]) => id).filter(id => !featured.includes(id))];
  styles.innerHTML = presets.map(id => {
    const [, label] = STYLES.find(([key]) => key === id);
    return `<button type="button" class="chip" data-style="${id}">
      <span class="style-art" aria-hidden="true"></span>
      <span>${label}</span><svg class="wb-icon" viewBox="0 0 24 24" aria-hidden="true"><path d="M5 12l5 5L19 7"/></svg></button>`;
  }).join('');
  function syncStyles() {
    const expanded = $('#wbShowStyles').getAttribute('aria-expanded') === 'true';
    // Keep the selected preset visible when collapsing the full list.
    const visible = new Set(featured);
    if (!visible.has(W.style) && presets.includes(W.style)) {
      visible.delete(featured.at(-1));
      visible.add(W.style);
    }
    for (const button of styles.children) {
      const id = button.dataset.style;
      button.hidden = !expanded && !visible.has(id);
      button.classList.toggle('on', id === W.style);
      button.setAttribute('aria-pressed', id === W.style);
    }
  }
  $('#wbShowStyles').onclick = event => {
    const button = event.currentTarget;
    const expand = button.getAttribute('aria-expanded') !== 'true';
    button.setAttribute('aria-expanded', expand);
    button.querySelector('span').textContent = expand ? '收起' : '全部 12';
    syncStyles();
  };
  $('.st-r .adv').addEventListener('toggle', ({ target }) => {
    if (target.open) target.scrollIntoView({ block: 'nearest' });
  });

  function render() {
    W.extraRefs = orderedExtraRefs(W.extraRefs);
    if (autoMode) W.mode = hasPerson() && W.garments.length ? 'tryon' : 'gen';
    const G = isGen();
    $$('[data-mode]').forEach(b => {
      b.classList.toggle('on', b.dataset.mode === W.mode);
      b.setAttribute('aria-pressed', String(b.dataset.mode === W.mode));
    });
    $('#wbPersons').innerHTML = W.persons
      .map((p, i) => `<div class="pp"><img src="${esc(p.url)}" alt="人物照片 ${i + 1}">${p.w && p.h ? `<small>${p.w}×${p.h}</small>` : ''}<button class="x" data-rmp="${i}" aria-label="移除">×</button></div>`)
      .join('');
    $('#wbPortraitPick').hidden = !!W.persons.length;
    $('#wbDrop').hidden = W.persons.length >= 3;
    $('#wbChar').hidden = !G || hasPerson();
    $('#wbChars').innerHTML = CHARS.map(c => `<button class="chip ${W.char === c[0] ? 'on' : ''}" data-char="${c[0]}">${c[1]}</button>`).join('');
    $('#wbCharTxt').hidden = W.char !== 'custom';
    $('#wbCharTxt').value = W.charTxt;
    $('#wbG').innerHTML = W.garments.length
      ? W.garments.map((g, i) => pickRow(g, 'costume', i)).join('')
      : '<button class="empty0" data-pick="costume"><span><b>選擇服裝</b></span></button>';
    $('#wbPo').innerHTML = W.poses.length
      ? W.poses.map((p, i) => pickRow(p, 'pose', i)).join('')
      : '<button class="empty0" data-pick="pose"><span><b>選擇姿勢</b></span></button>';
    renderHairScene();
    renderOther();

    if ($('#wbClearAll')) $('#wbClearAll').hidden = !allSelectedCount();
    $('#wbBatch').hidden = poseGroups(W.poses).length < 2;
    $$('[data-bm]').forEach(b => b.classList.toggle('on', b.dataset.bm === W.bm));
    $('#wbAllAng').hidden = W.poses.length !== 1 || !A.ITEMS[(W.poses[0] || {}).k];
    syncStyles();
    syncRatios();
    syncCounts();
    $('#wbKeepBg').checked = W.keepBg;
    $('#wbKeepBg').closest('label').hidden = G || !hasPerson();
    $$('[data-pl]').forEach(b => b.classList.toggle('on', b.dataset.pl === W.pl));

    const ok = configured();
    $('#wbDot').className = 'dot' + (ok ? ' on' : '');
    $('#wbProv').textContent = provLabel() || '配置 API';
    $('#wbCfg').title = provLabel() || '配置 API';
    $('#wbDot2').className = 'dot' + (ok ? ' on' : '');
    $('#wbProv2').textContent = ok ? PROV[cfg.prov].name : '未配置 API';

    const hairCount = W.extraRefs.filter(r => refType(r) === 'hair').length;
    const sceneCount = W.extraRefs.filter(r => refType(r) === 'scene').length;
    const sizes = [W.persons.length, W.garments.length, W.poses.length, hairCount, sceneCount];
    for (const step of $$('.primary-materials .step, .styling-materials .step')) {
      const size = sizes[Number(step.dataset.s) - 1] || 0;
      step.classList.toggle('done', size > 0);
      const moreBtn = step.querySelector('.pick-more');
      if (moreBtn) moreBtn.hidden = !size || (step.dataset.s === '1' && size >= 3);
    }

    const jobs = nJobs();
    $('#wbTotal').textContent = `${jobs} 張`;
    $('#wbEst').textContent = `將生成 ${jobs} 張`;
    updateStart();
    paintBoard();
    SV('wbSel', {
      r: W.persons.filter(p => p.k).map(p => p.k),
      g: W.garments.filter(g => g.kind === 'lib').map(g => (g.ai == null ? g.k : [g.k, g.ai])),
      p: W.poses.filter(p => p.kind !== 'file' && p.k).map(p => [p.k, p.ai]),
      e: W.exprs.map(e => [e.k, e.ai]),
      x: W.extraRefs.filter(x => x.kind !== 'file' && x.k).map(x => [x.k, x.ai]),
    });
    reprompt();
  }

  // ---------- Uploads & Slot Events ----------
  // A library selection can enable Generate while a dropped photo is still decoding.
  // Keep the draft ineligible for submission until all its uploads are ready.
  const trackUploads = handler => async (...args) => {
    preparingUploads++;
    updateStart();
    try {
      await handler(...args);
    } finally {
      preparingUploads--;
      updateStart();
    }
  };

  const libPortrait = ref => ({ kind: 'portrait', k: ref.k, url: A.ITEMS[ref.k].m });

  function addPortrait(it) {
    if (W.persons.length >= 3) return toast('最多 3 張人物照片');
    W.persons.push(libPortrait(it));
    render();
    toast(W.mode === 'gen' ? '已設為臉部參考（生成時保持這張臉）' : '已設為人物照片');
  }

  const addPersons = trackUploads(async fileList => {
    const files = [...fileList].filter(f => /^image\//.test(f.type));
    if (!files.length) return toast('請選擇圖片檔案');
    for (const f of files) {
      if (W.persons.length >= 3) {
        toast('最多 3 張人物照片');
        break;
      }
      const u = URL.createObjectURL(f);
      try {
        const res = await toJpeg(u, 1536);
        W.persons.push({ blob: res.blob, url: URL.createObjectURL(res.blob), w: res.w, h: res.h });
      } catch {
        toast('無法讀取這張圖片');
      } finally {
        URL.revokeObjectURL(u);
      }
    }
    render();
  });

  const addGarmentFiles = trackUploads(async fileList => {
    const files = [...fileList].filter(f => /^image\//.test(f.type));
    if (!files.length) return toast('請選擇圖片檔案');
    for (const file of files) {
      if (W.garments.length >= 2) {
        toast('最多 2 張服裝參考圖');
        break;
      }
      const url = URL.createObjectURL(file);
      try {
        const result = await toJpeg(url, 1280);
        W.garments.push(fileItem(result.blob, file.name));
      } catch {
        toast('無法讀取服裝圖');
      } finally {
        URL.revokeObjectURL(url);
      }
    }
    render();
  });

  const addPoseFiles = trackUploads(async fileList => {
    const files = [...fileList].filter(f => /^image\//.test(f.type));
    if (!files.length) return toast('請選擇圖片檔案');
    for (const file of files) {
      if (W.poses.length >= 6) {
        toast('最多選擇 6 張姿勢參考圖');
        break;
      }
      const url = URL.createObjectURL(file);
      try {
        const result = await toJpeg(url, 1280);
        W.poses.push(fileItem(result.blob, file.name, 'pose'));
      } catch {
        toast('無法讀取姿勢圖');
      } finally {
        URL.revokeObjectURL(url);
      }
    }
    render();
  });

  const addExtraFiles = trackUploads(async (fileList, type) => {
    const files = [...fileList].filter(f => /^image\//.test(f.type));
    if (!files.length) return toast('請選擇圖片檔案');
    const limitMsg = type === 'hair' ? '最多 2 張髮型參考圖' : '最多 2 張場景參考圖';
    const failMsg = type === 'hair' ? '無法讀取髮型圖' : '無法讀取場景圖';
    for (const file of files) {
      if (W.extraRefs.filter(r => refType(r) === type).length >= HAIR_SCENE_LIMIT) {
        toast(limitMsg);
        break;
      }
      const url = URL.createObjectURL(file);
      try {
        const result = await toJpeg(url, 1280);
        W.extraRefs.push(fileItem(result.blob, file.name, type));
      } catch {
        toast(failMsg);
      } finally {
        URL.revokeObjectURL(url);
      }
    }
    render();
  });

  const bindDrop = (el, fn) => {
    if (!el) return;
    ['dragenter', 'dragover'].forEach(evt => el.addEventListener(evt, e => { e.preventDefault(); el.classList.add('over'); }));
    ['dragleave', 'drop'].forEach(evt => el.addEventListener(evt, e => { e.preventDefault(); el.classList.remove('over'); }));
    el.addEventListener('drop', e => fn(e.dataTransfer.files));
  };
  bindDrop($('.person-step'), addPersons);
  bindDrop($('.garment-step'), addGarmentFiles);
  bindDrop($('.pose-step'), addPoseFiles);
  bindDrop($('.hair-step'), files => addExtraFiles(files, 'hair'));
  bindDrop($('.scene-step'), files => addExtraFiles(files, 'scene'));

  $('#wbFile').onchange = e => { addPersons(e.target.files); e.target.value = ''; };
  $('#wbGFile').onchange = e => { addGarmentFiles(e.target.files); e.target.value = ''; };
  if ($('#wbPoseFile')) $('#wbPoseFile').onchange = e => { addPoseFiles(e.target.files); e.target.value = ''; };
  if ($('#wbHairFile')) $('#wbHairFile').onchange = e => { addExtraFiles(e.target.files, 'hair'); e.target.value = ''; };
  if ($('#wbSceneFile')) $('#wbSceneFile').onchange = e => { addExtraFiles(e.target.files, 'scene'); e.target.value = ''; };
  for (const label of $$('.upload-link')) {
    label.addEventListener('keydown', e => {
      if (e.key === 'Enter' || e.key === ' ') {
        e.preventDefault();
        label.querySelector('input').click();
      }
    });
  }
  document.addEventListener('paste', e => {
    if (document.body.classList.contains('studio') && !/INPUT|TEXTAREA/.test(document.activeElement.tagName)) {
      const files = [...e.clipboardData.files].filter(f => /^image/.test(f.type));
      if (files.length) addPersons(files);
    }
  });

  $('#studio').addEventListener('click', e => {
    const t = e.target;
    let b;
    if ((b = t.closest('[data-rm]'))) {
      const refs = { pose: W.poses, expr: W.exprs, costume: W.garments, other: W.extraRefs }[b.dataset.rm];
      const index = Number(b.dataset.i);
      const group = b.closest('.step,.material-extras');
      const type = b.closest('.pick').dataset.type;
      const [ref] = refs.splice(index, 1);
      if (ref.blob) URL.revokeObjectURL(ref.url);
      render();
      const remaining = group.querySelectorAll(`[data-rm="${b.dataset.rm}"]`);
      const next = remaining[Math.min(index, remaining.length - 1)] ||
        group.querySelector(`[data-pick="${type}"]:not([hidden])`) ||
        group.querySelector('.empty0');
      next?.focus({ preventScroll: true });
    }
    if ((b = t.closest('[data-rmp]'))) {
      const i = Number(b.dataset.rmp);
      const [person] = W.persons.splice(i, 1);
      if (person.blob) URL.revokeObjectURL(person.url);
      render();
      ($(`#wbPersons [data-rmp="${Math.min(i, W.persons.length - 1)}"]`) || $('#wbPortraitPick')).focus({ preventScroll: true });
    }
    if ((b = t.closest('[data-pick]'))) picker(b.dataset.pick, b);
    if ((b = t.closest('[data-pl]'))) { W.pl = b.dataset.pl; SV('wbPl', W.pl); reprompt(true); saveDraft(); render(); }
    if ((b = t.closest('[data-mode]'))) { setMode(b.dataset.mode); render(); }
    if ((b = t.closest('[data-char]'))) { W.char = b.dataset.char; SV('wbChar', W.char); render(); }
    if ((b = t.closest('[data-style]'))) { W.style = b.dataset.style; W.dirtyStyle = 1; SV('wbStyle', W.style); render(); }
    if ((b = t.closest('[data-bm]'))) { W.bm = b.dataset.bm; SV('wbBm', W.bm); render(); }
  });

  $('#studio').addEventListener('change', e => {
    const sel = e.target.closest('[data-ang]');
    if (sel) {
      const slot = sel.dataset.slot;
      const index = sel.dataset.ang;
      const refs = { pose: W.poses, expr: W.exprs, costume: W.garments, other: W.extraRefs }[slot];
      refs[Number(index)].ai = Number(sel.value);
      render();
      $(`#studio [data-slot="${slot}"][data-ang="${index}"]`).focus({ preventScroll: true });
    } else if (e.target.id === 'wbN' || e.target.id === 'wbAR') {
      saveDraft();
      render();
    } else if (e.target.id === 'wbShot') {
      W.shot = Object.hasOwn(SHOTS, e.target.value) ? e.target.value : 'auto';
      SV('wbShot', W.shot);
      render();
    } else if (e.target.id === 'wbKeepBg') {
      W.keepBg = e.target.checked;
      SV('wbKeepBg', W.keepBg);
      render();
    }
  });

  $('#wbCharTxt').oninput = e => { W.charTxt = e.target.value; SV('wbCharTxt', W.charTxt); reprompt(); updateStart(); };
  $('#wbAllAng').onclick = () => {
    const p = W.poses[0];
    const it = A.ITEMS[p.k];
    W.poses = it.angles.slice(0, 6).map((_, i) => ({ kind: 'lib', k: p.k, ai: i }));
    toast(`已展開 ${W.poses.length} 個角度`);
    render();
  };
  $('#wbPrompt').oninput = () => {
    W.dirty = $('#wbPrompt').value !== (W.autoPrompt ?? '');
    saveDraft();
    updateStart();
  };
  const promptDialog = $('#wbPromptDialog');
  $('#wbExpandPrompt').onclick = () => {
    promptDialog.returnValue = '';
    $('#wbPromptDraft').value = $('#wbPrompt').value;
    promptDialog.showModal();
  };
  promptDialog.onclose = () => {
    const prompt = $('#wbPrompt');
    const draft = $('#wbPromptDraft');
    if (promptDialog.returnValue === 'save' && prompt.value !== draft.value) {
      prompt.value = draft.value;
      prompt.dispatchEvent(new Event('input', { bubbles: true }));
    }
    draft.value = '';
  };
  $('#wbExtra').oninput = () => { reprompt(); saveDraft(); updateStart(); };
  if ($('#wbNeg')) $('#wbNeg').oninput = () => { reprompt(); saveDraft(); updateStart(); };
  if ($('#wbNegFill')) {
    $('#wbNegFill').onclick = () => {
      const box = $('#wbNeg');
      if (!box) return;
      box.value = DEFAULT_NEG[W.pl === 'zh' ? 'zh' : 'en'];
      reprompt();
      saveDraft();
      updateStart();
      toast('已填入常用避坑詞');
    };
  }
  $('#wbReP').onclick = () => { reprompt(true); saveDraft(); updateStart(); toast('已按當前選擇重新生成提示詞'); };

  function resolvedStudioRefs(inputs = W, lang = W.pl) {
    const publicSite = document.querySelector('link[rel=canonical]')?.href || location.origin + '/';
    const selected = [
      ...(inputs.persons || []),
      ...(inputs.garments || []),
      ...(inputs.poses || []),
      ...(inputs.exprs || []),
      ...orderedExtraRefs(inputs.extraRefs),
    ];
    return selected.map((r, i) => {
      const it = r.k ? A.ITEMS[r.k] : null;
      if (!it) return { slot: i + 1, label: r.name || 'Local upload', url: null, item: null };
      const ref = window.PoseWearReferences?.reference(it, r.ai ?? it.ai ?? 0, publicSite, lang, publicSite);
      return { slot: i + 1, label: ref?.label || A.title(it), url: ref?.url || null, item: it, ai: r.ai ?? it.ai ?? 0 };
    });
  }

  function formatPrompt(fmt) {
    const ar = $('#wbAR').value;
    const neg = ($('#wbNeg')?.value || '').trim();
    const extra = ($('#wbExtra')?.value || '').trim();
    const style = STYLES.find(s => s[0] === W.style) || STYLES[0];
    const shotEntry = SHOTS[W.shot || 'auto'] || SHOTS.auto;
    const ch = CHARS.find(c => c[0] === W.char) || CHARS[0];
    const refs = resolvedStudioRefs(W, 'en');

    if (fmt === 'json') {
      return JSON.stringify(
        {
          app: 'PoseWear',
          mode: W.mode,
          aspectRatio: ar,
          style: W.style,
          shot: W.shot,
          prompt: $('#wbPrompt').value.trim(),
          negativePrompt: neg,
          references: refs.map(({ slot, label, url }) => ({ slot, label, url })),
        },
        null,
        2
      );
    }

    const parts = [];
    if (W.persons.length) {
      const pNames = W.persons.map(p => (p.k && A.ITEMS[p.k] ? A.prompt(A.ITEMS[p.k], 'en') : '')).filter(Boolean);
      parts.push(pNames.length ? pNames.join(', ') : 'same person from reference photo');
    } else {
      parts.push((W.char === 'custom' ? W.charTxt : ch[2]) || ch[2] || 'adult model');
    }
    for (const g of W.garments) {
      const it = g.k && A.ITEMS[g.k];
      if (it) parts.push(it.en.replace(/^[^,]*outfit,\s*/i, ''));
    }
    for (const p of W.poses) {
      const it = p.k && A.ITEMS[p.k];
      if (it) parts.push(A.prompt({ ...it, ai: p.ai ?? it.ai }, 'en'));
      else parts.push('custom pose from reference image');
    }
    for (const e of W.exprs) {
      const it = e.k && A.ITEMS[e.k];
      if (it) parts.push(it.en);
    }
    for (const x of orderedExtraRefs(W.extraRefs)) {
      const it = x.k && A.ITEMS[x.k];
      if (it) parts.push(A.prompt({ ...it, ai: x.ai ?? it.ai }, 'en'));
      else if (refType(x) === 'hair') parts.push('custom hairstyle from reference image');
      else if (refType(x) === 'scene') parts.push('custom environment and lighting from reference image');
    }
    if (shotEntry[0]) parts.push(shotEntry[0]);
    if (style[2]) parts.push(style[2]);
    if (extra) parts.push(extra);

    const body = parts.map(s => String(s || '').trim().replace(/[.,;]+$/, '')).filter(Boolean).join(', ');

    if (fmt === 'sd') {
      const pos = ['masterpiece, best quality', body].filter(Boolean).join(', ');
      const negLine = neg || DEFAULT_NEG.en;
      return `${pos}\nNegative prompt: ${negLine}`;
    }

    // Midjourney format
    const urls = refs.map(r => r.url).filter(Boolean);
    const flags = [];
    if (ar !== 'auto') flags.push(`--ar ${ar}`);
    if (neg) flags.push(`--no ${neg.replace(/[，、；;]+/g, ', ')}`);
    return [...urls, body || $('#wbPrompt').value.trim(), ...flags].filter(Boolean).join(' ');
  }

  function copyStudioBrief(text, inputs, lang) {
    if (!$('#copyRefs').checked) return A.copy(text, '提示詞');
    const selected = [
      ...(inputs.persons || []),
      ...(inputs.garments || []),
      ...(inputs.poses || []),
      ...(inputs.exprs || []),
      ...orderedExtraRefs(inputs.extraRefs),
    ];
    const known = selected.filter(r => r.k);
    const copyCurrent = () => {
      const items = selected.flatMap(r => (r.k ? (A.ITEMS[r.k] ? [{ ...A.ITEMS[r.k], ai: r.ai ?? 0 }] : []) : [null]));
      return A.copyBrief(text, items, lang, '提示詞');
    };
    if (known.every(r => A.ITEMS[r.k])) return copyCurrent();
    return A.needKeys(known.map(r => r.k)).then(copyCurrent).catch(() => toast('素材未能載入，請重試'));
  }
  $('#wbCopyP').onclick = () => copyStudioBrief($('#wbPrompt').value, W, W.pl);

  const fmtMenu = $('#wbFmtMenu');
  if (fmtMenu) {
    fmtMenu.addEventListener('click', e => {
      const btn = e.target.closest('[data-fmt]');
      if (!btn) return;
      const fmt = btn.dataset.fmt;
      fmtMenu.open = false;
      const labels = { mj: 'Midjourney 格式', sd: 'SD / NovelAI 標籤', json: '結構化 JSON' };
      A.copy(formatPrompt(fmt), labels[fmt] || '提示詞');
    });
    document.addEventListener('pointerdown', e => {
      if (fmtMenu.open && !fmtMenu.contains(e.target)) fmtMenu.open = false;
    });
  }

  // ---------- Material Picker Modal ----------
  let pkType = 'costume';
  let pkSink = null;
  let pkItems = null;
  let pkLastId = '';
  let pkTimer;
  let pkFav = false;
  let pkCat = '';
  let pkMatches = [];
  let pkRendered = 0;

  const poseType = type => type === 'pose' || type === 'depth';
  const pkItemCat = it => it.cat || it.sec || it.era || it.emo || '';

  function pickerRefs() {
    if (pkSink) return pkSink.keys().map(k => A.ITEMS[k]).filter(A.ok);
    if (poseType(pkType)) return W.poses;
    if (garmentTypes.includes(pkType)) return W.garments;
    if (pkType === 'portrait') return W.persons;
    return pkType === 'expr' ? W.exprs : W.extraRefs;
  }

  function picker(type, opener = document.activeElement) {
    const initialKey = opener?.dataset.pkKey;
    pkLastId = A.ITEMS[initialKey]?.id || '';
    $('#pkQ').value = '';
    pkFav = false;
    pkCat = '';
    openDialog($('#pk'), $('#pkQ'), opener);
    showPickerType(type, null, initialKey);
  }

  function pickerPoseTitle() {
    if (pkSink) return '選擇姿勢';
    return W.poses.length ? `姿勢參考圖（${W.poses.length}/6 張）` : '選擇姿勢參考圖（最多 6 張）';
  }

  function pickerAnchor() {
    const grid = $('#pkG');
    const view = grid.getBoundingClientRect();
    const visible = [];
    for (const card of grid.querySelectorAll('button[data-k]')) {
      const rect = card.getBoundingClientRect();
      if (rect.top >= view.bottom) break;
      if (rect.bottom <= view.top) continue;
      const anchor = { item: A.ITEMS[card.dataset.k], angle: +card.dataset.ai, offset: rect.top - view.top };
      if (anchor.item.id === pkLastId) visible.unshift(anchor);
      else visible.push(anchor);
    }
    return { visible, scroll: grid.scrollTop };
  }

  function drawPkFilters() {
    const bar = $('#pkBar');
    const favBtn = $('#pkFavOnly');
    const catsEl = $('#pkCats');
    if (!bar || !pkItems) return;
    const visible = pkItems.filter(A.ok);
    const favCount = visible.filter(it => A.st.fav.has(it.k)).length;
    if (!favCount) pkFav = false;
    favBtn.hidden = !favCount;
    favBtn.classList.toggle('on', pkFav);
    favBtn.setAttribute('aria-pressed', String(pkFav));

    const counts = new Map();
    for (const it of visible) {
      if (pkFav && !A.st.fav.has(it.k)) continue;
      const cat = pkItemCat(it);
      if (cat) counts.set(cat, (counts.get(cat) || 0) + 1);
    }
    if (pkCat && !counts.has(pkCat)) pkCat = '';
    const entries = [...counts.entries()].sort((a, b) => b[1] - a[1]);
    if (entries.length >= 2) {
      catsEl.innerHTML =
        `<button type="button" class="chip ${!pkCat ? 'on' : ''}" data-pk-cat="" aria-pressed="${!pkCat}">全部</button>` +
        entries.map(([cat, n]) => `<button type="button" class="chip ${pkCat === cat ? 'on' : ''}" data-pk-cat="${esc(cat)}" aria-pressed="${pkCat === cat}">${esc(cat)}<i>${n}</i></button>`).join('');
      catsEl.hidden = false;
    } else {
      catsEl.innerHTML = '';
      catsEl.hidden = true;
    }
    bar.hidden = favBtn.hidden && catsEl.hidden;
  }

  async function showPickerType(type, anchor, initialKey) {
    clearTimeout(pkTimer);
    const prevPose = poseType(pkType) && poseType(type);
    pkType = type;
    pkItems = null;
    if (!prevPose) { pkFav = false; pkCat = ''; }

    const poses = poseType(type);
    $('#pkPoseTypes').hidden = !poses;
    for (const tab of $$('#pkPoseTypes button')) {
      const on = tab.dataset.pkType === type;
      tab.classList.toggle('on', on);
      tab.setAttribute('aria-pressed', on);
    }

    const group = garmentTypes.includes(type) ? garmentTypes : otherTypes.includes(type) ? otherTypes : null;
    const tabs = $('#pkMaterialTypes');
    tabs.hidden = !group;
    if (group) {
      if (tabs.dataset.group !== group[0]) {
        tabs.innerHTML = group.map(kind => typeButton(kind, 'data-pk-material')).join('');
        tabs.dataset.group = group[0];
      }
      for (const tab of tabs.children) {
        const active = tab.dataset.pkMaterial === type;
        tab.classList.toggle('on', active);
        tab.setAttribute('aria-pressed', String(active));
      }
    }

    if ($('#pkBar')) $('#pkBar').hidden = true;
    $('#pkDone').hidden = false;
    $('#pkT').textContent = poses ? pickerPoseTitle() : group === otherTypes ? '其他素材' : group === garmentTypes ? '選擇服裝' : '選擇人物';
    const grid = $('#pkG');
    if (!A.DATA[type]) grid.innerHTML = '<div class="skel"></div>'.repeat(12);

    try {
      const items = await A.load(type);
      if (pkType !== type || $('#pk').hidden) return;
      pkItems = items;
      if (type === 'depth' && A.DATA.pose) {
        const end = A.DATA.pose.length;
        const rank = it => (A.counterpartType(it) ? (A.ITEMS['p:' + it.id]?.ord ?? end) : end);
        pkItems = [...items].sort((a, b) => rank(a) - rank(b));
      }
      drawPkFilters();
      drawPk(initialKey);
      if (initialKey) grid.querySelector(`[data-k="${CSS.escape(initialKey)}"]`)?.scrollIntoView({ block: 'nearest' });
      if (anchor) {
        for (const { item, angle, offset } of anchor.visible) {
          const mate = A.poseCounterpart(item, angle);
          const card = mate && grid.querySelector(`[data-k="${CSS.escape(mate.item.k)}"]`);
          if (!card) continue;
          grid.scrollTop += card.getBoundingClientRect().top - grid.getBoundingClientRect().top - offset;
          return;
        }
        grid.scrollTop = anchor.scroll;
      }
    } catch {
      if (pkType === type && !$('#pk').hidden) grid.textContent = '素材載入失敗，請關閉後重試';
    }
  }

  function pickerPoseAngles(refs) {
    const angles = new Map();
    for (const ref of refs) {
      const item = A.ITEMS[ref.k];
      if (!A.ok(item)) continue;
      const index = ref.ai ?? item.ai;
      if (item.type === pkType) { angles.set(item.k, index); continue; }
      const mate = A.poseCounterpart(item, index);
      if (mate && !angles.has(mate.item.k)) angles.set(mate.item.k, mate.angle);
    }
    return angles;
  }

  function drawPk(initialKey) {
    if (!pkItems) return;
    const words = $('#pkQ').value.trim().toLowerCase().split(/\s+/).filter(Boolean);
    pkMatches = pkItems.filter(it => {
      if (!A.ok(it)) return false;
      if (pkFav && !A.st.fav.has(it.k)) return false;
      if (pkCat && pkItemCat(it) !== pkCat) return false;
      if (!words.length) return true;
      const text = [
        it.id, it.no, it.ti, it.zh, it.en, it.ja,
        it.line, it.lineEn, it.lineJa, it.cat, it.catEn, it.catJa,
        it.kw, it.sec, it.len, it.st,
        ...(it.angles || []).flatMap(a => [a.zh, a.en, a.ja]),
      ].join(' ').toLowerCase();
      return words.every(word => text.includes(word));
    });

    const grid = $('#pkG');
    grid.replaceChildren();
    pkRendered = 0;
    if (pkMatches.length) {
      const count = poseType(pkType)
        ? pkMatches.length
        : Math.max(150, initialKey ? 1 + pkMatches.findIndex(it => it.k === initialKey) : 0);
      appendPickerItems(count);
    } else {
      grid.innerHTML = '<p class="fine">沒有匹配的結果</p>';
    }
    grid.scrollTop = 0;
  }

  function appendPickerItems(count) {
    const refs = pickerRefs();
    const selected = new Set(refs.map(ref => ref.k));
    const poses = poseType(pkType);
    const angles = poses ? pickerPoseAngles(refs) : null;
    const items = pkMatches.slice(pkRendered, pkRendered + count);
    const markup = items
      .map(it => {
        const on = selected.has(it.k);
        const label = esc(A.title(it));
        const angle = poses ? (angles.get(it.k) ?? it.ai) : null;
        const src = poses ? A.ath(it.angles[angle].t) : A.thumb(it);
        return `<button type="button" data-k="${esc(it.k)}"${poses ? ` data-ai="${angle}"` : ''} aria-pressed="${on}" class="${pkType} ${on ? 'on' : ''}" title="${label}"><img loading="lazy" src="${esc(src)}"${it.ref ? ` referrerpolicy="${esc(it.ref)}"` : ''} alt=""><span>${label}</span></button>`;
      })
      .join('');
    $('#pkG').insertAdjacentHTML('beforeend', markup);
    pkRendered += items.length;
  }

  $('#pkG').addEventListener('scroll', e => {
    const grid = e.currentTarget;
    if (pkItems && pkRendered < pkMatches.length && grid.scrollHeight - grid.scrollTop - grid.clientHeight < grid.clientHeight) {
      appendPickerItems(150);
    }
  }, { passive: true });
  $('#pkQ').oninput = () => {
    pkLastId = '';
    clearTimeout(pkTimer);
    pkTimer = setTimeout(drawPk, 150);
  };

  function pkClose() {
    clearTimeout(pkTimer);
    pkItems = null;
    const dialog = $('#pk');
    const opener = dialogOpeners.get(dialog);
    if (!pkSink) render();
    pkSink = null;
    closeDialog(dialog);
    if (opener?.dataset.pick && !opener.isConnected) {
      const type = opener.dataset.pick === 'depth' ? 'pose' : opener.dataset.pick;
      const key = opener.dataset.pkKey;
      const board = key && $('#wbBoardCards').querySelector(`[data-pk-key="${CSS.escape(key)}"]`);
      const slot = [...$$(`#studio .step [data-pick="${CSS.escape(type)}"]`)].find(el => el.getClientRects().length);
      (board || slot || $('#wbOther summary')).focus({ preventScroll: true });
    }
  }
  $('#pkX').onclick = pkClose;
  $('#pkDone').onclick = pkClose;
  $('#pk').onclick = e => {
    if (e.target.id === 'pk') return pkClose();
    if (e.target.closest('#pkFavOnly')) { pkFav = !pkFav; drawPkFilters(); drawPk(); return; }
    const catBtn = e.target.closest('[data-pk-cat]');
    if (catBtn) { pkCat = catBtn.dataset.pkCat; drawPkFilters(); drawPk(); return; }
    const tab = e.target.closest('[data-pk-type]');
    if (tab) { if (tab.dataset.pkType !== pkType) showPickerType(tab.dataset.pkType, pickerAnchor()); return; }
    const material = e.target.closest('[data-pk-material]');
    if (material) { if (material.dataset.pkMaterial !== pkType) showPickerType(material.dataset.pkMaterial); return; }

    const card = e.target.closest('#pkG [data-k]');
    if (!card) return;
    const key = card.dataset.k;
    const item = A.ITEMS[key];
    const angle = poseType(pkType) ? +card.dataset.ai : undefined;
    let on;
    if (pkSink) {
      on = pkSink.toggle(key, angle);
    } else if (poseType(pkType)) {
      on = !W.poses.some(ref => ref.k === key);
      if (!on) W.poses = W.poses.filter(ref => ref.k !== key);
      else if (W.poses.length >= 6) return toast('最多選擇 6 張姿勢參考圖');
      else W.poses.push({ kind: 'lib', k: key, ai: angle });
      $('#pkT').textContent = pickerPoseTitle();
    } else if (pkType === 'portrait') {
      const index = W.persons.findIndex(ref => ref.k === key);
      on = index < 0;
      if (!on) W.persons.splice(index, 1);
      else if (W.persons.length < 3) W.persons.push(libPortrait(item));
      else return toast('最多 3 張人物照片');
    } else {
      const refs = pickerRefs();
      const index = refs.findIndex(ref => ref.k === key);
      on = index < 0;
      if (!on) {
        refs.splice(index, 1);
      } else if (pkType === 'expr') {
        refs.splice(0, refs.length, libItem(item));
        for (const prior of $('#pkG').querySelectorAll('[aria-pressed="true"]')) {
          prior.classList.remove('on');
          prior.setAttribute('aria-pressed', 'false');
        }
      } else if (garmentTypes.includes(pkType) && refs.length >= 2) {
        return toast('最多 2 張服裝參考圖');
      } else if ((pkType === 'hair' || pkType === 'scene') && refs.filter(r => refType(r) === pkType).length >= HAIR_SCENE_LIMIT) {
        return toast(pkType === 'hair' ? '最多 2 張髮型參考圖' : '最多 2 張場景參考圖');
      } else {
        refs.push(libItem(item));
      }
    }
    card.classList.toggle('on', on);
    card.setAttribute('aria-pressed', on);
    pkLastId = item.id;
  };

  // ---------- Neutral Wording Rewriter (reduces false safety flags without altering outfit/pose) ----------
  const NEUTRAL = [
    [/(?:胸部|臀部|腰臀|身材)(?:曲線|線條)?(?:突出|豐滿|飽滿|凸顯)/g, ''],
    [/凸顯(?:身材|曲線|胸部|臀部)/g, ''],
    [/火辣|撩人|誘惑|魅惑|勾人|性感/g, '時尚'],
    [/緊身/g, '修身'],
    [/露肩/g, '一字肩'],
    [/露背/g, '開背設計'],
    [/露臍/g, '短款'],
    [/低胸/g, 'V 領'],
    [/透視/g, '薄紗拼接'],
    [/比基尼|泳裝|泳衣/g, '泳池邊時裝'],
    [/情趣內衣|內衣/g, '內搭'],
    [/裸露|裸體|半裸/g, ''],
    [/\b(?:emphasi[sz]ing|accentuating|showing off|highlighting) (?:her |his |the )?(?:curves|figure|body|bust|chest|hips|cleavage)\b/gi, ''],
    [/\b(?:curvy|voluptuous|busty)\b/gi, ''],
    [/\b(?:sexy|seductive|sultry|alluring|provocative|hot)\b/gi, 'stylish'],
    [/\b(?:skin-?tight|bodycon)\b/gi, 'fitted'],
    [/\btight\b/gi, 'fitted'],
    [/\boff[- ]the[- ]shoulder\b/gi, 'off-shoulder neckline'],
    [/\bbackless\b/gi, 'open-back design'],
    [/\b(?:bikini|swimsuit|swimwear)\b/gi, 'swimwear fashion catalog piece'],
    [/\b(?:lingerie|underwear|bra and panties)\b/gi, 'loungewear catalog set'],
    [/\b(?:nude|naked|topless|cleavage|bust|busty)\b/gi, ''],
    [/\bsee-?through\b/gi, 'sheer-panel'],
    [/\blow-?cut\b/gi, 'V-neck'],
  ];

  const FRAME = {
    en: 'Professional e-commerce fashion try-on photo for a clothing catalog. The subject is an adult, fully clothed in exactly the reference garments (same design, color and cut, nothing added or removed), keeping the same identity, in a natural, relaxed, non-suggestive pose, in a tasteful studio or lifestyle setting.',
    zh: '服裝電商的專業試穿照片，用於商品目錄。人物是成年人，完整穿著參考圖中的服裝（款式、顏色、剪裁完全一致，不增不減），保持同一人的長相，姿勢自然放鬆，場景為簡潔的影棚或生活場景。',
  };

  const neutralOn = () => LS('wbNeutral') !== false;
  $('#wbNeutral').checked = neutralOn();
  $('#wbNeutral').onchange = e => {
    SV('wbNeutral', e.target.checked);
    toast(e.target.checked ? '已開啟減少誤攔截' : '已關閉減少誤攔截，將按原提示詞傳送');
  };

  const isAdultJob = (garments, set) =>
    [...garments, ...set].some(g => g.kind === 'lib' && A.ITEMS[g.k] && A.ITEMS[g.k].a);

  function neutralize(text, lang) {
    let out = text;
    for (const [pattern, replacement] of NEUTRAL) {
      out = out.replace(pattern, replacement ? `\x01${replacement}\x01` : '\x02');
    }
    out = out
      .replace(/\b(with|and|in)\s+\x02\s+(?:and|with)\b/gi, '$1')
      .replace(/\x01\x02*\x01/g, '、')
      .replace(/\x01\s+\x01/g, ' ')
      .replace(/[\x01]/g, '')
      .replace(/\s*\x02\s*/g, ' ')
      .replace(/(^|[，,、；;：:。.\n])\s*(?:and|with|,)?\s*(?=[，,、；;：:。.\n]|$)/g, '$1')
      .replace(/([，、；])[，、；]+/g, '$1')
      .replace(/([,;])\s*[,;]+/g, '$1')
      .replace(/[ \t]{2,}/g, ' ')
      .replace(/\s+([,.;，。；、])/g, '$1')
      .replace(/^[，,、]\s*|[，,、]\s*$/gm, '')
      .replace(/[,，、]\s*([.。;；])/g, '$1');
    const isZh = /[\u4e00-\u9fa5]/.test(out.slice(0, 40)) && lang !== 'en';
    return FRAME[isZh ? 'zh' : 'en'] + '\n' + out;
  }

  // ---------- Provider Settings Dialog ----------
  let checkpoints = [];
  let connectionCheck = null;

  function cancelConnectionCheck() {
    if (connectionCheck) connectionCheck.abort();
    connectionCheck = null;
  }

  function showCheckpoints(selected, files) {
    const field = $('#cfCheckpoint');
    field.replaceChildren(new Option('選擇模型', ''), ...files.map(file => new Option(file, file)));
    field.value = files.includes(selected) ? selected : '';
  }

  function relayFields() {
    const custom = $('[name=prov]:checked').value === 'custom';
    const proto = $('#cfProto').value;
    $('#cfProtoW').hidden = !custom;
    $('#cfFieldW').hidden = !custom || proto !== 'edits';
    $('#cfJsonFieldW').hidden = !custom || proto !== 'json';
    $('#cfGeminiAuthW').hidden = !custom || proto !== 'gemini';
    $('#cfSizeModeW').hidden = $('#cfResponseFormatW').hidden = !custom || !['json', 'edits'].includes(proto);
    if (custom) {
      $('#cfModel').placeholder = PROV.custom.model;
      $('#cfHelp').textContent = '直連時，瀏覽器將金鑰和圖片發給填寫的地址；啟用本站代理後經本站轉發。http/https 與任意埠均可。';
    }
  }

  function cfgFill(settings) {
    cancelConnectionCheck();
    const preset = settings.prov === 'local' && localPreset;
    $('#cfCheckpointW').hidden = !preset;
    if (preset) {
      const files = settings.checkpoint && !checkpoints.includes(settings.checkpoint)
        ? [settings.checkpoint, ...checkpoints]
        : checkpoints;
      showCheckpoints(settings.checkpoint, files);
    }
    $('#cfg').classList.toggle('local-engine', settings.prov === 'local');
    $$('[name=prov]').forEach(r => { r.checked = r.value === settings.prov; });
    const P = PROV[settings.prov];
    $('#cfBase').value = settings.base;
    $('#cfBase').placeholder = P.base || 'https://你的中轉地址/v1';
    $('#cfKey').value = settings.key;
    $('#cfKey').placeholder = settings.prov === 'gemini' ? 'AIza…' : 'sk-… / 方舟 API Key';
    $('#cfModel').value = settings.model;
    $('#cfModel').placeholder = P.model;
    $('#cfModels').innerHTML = P.models.map(m => `<option value="${m}">`).join('');
    $('#cfField').value = settings.field;
    $('#cfProto').value = settings.proto;
    $('#cfJsonField').value = settings.jsonField;
    $('#cfGeminiAuth').value = settings.geminiAuth;
    $('#cfSizeMode').value = settings.sizeMode;
    $('#cfResponseFormat').value = settings.responseFormat;
    const presetsWrap = $('#cfPresetsW');
    if (presetsWrap) {
      presetsWrap.hidden = settings.prov !== 'custom';
      const presetsBox = $('#cfPresets');
      if (presetsBox && relayPresets.length) {
        const fixedBase = relayPresets.find(p => p.base && p.base === settings.base);
        presetsBox.innerHTML = relayPresets
          .map(p => {
            const on = settings.proto === p.proto && settings.model === p.model &&
              (fixedBase ? p === fixedBase : !p.base);
            return `<button type="button" class="chip${on ? ' on' : ''}" data-preset="${esc(p.id)}">${esc(p.label)}</button>`;
          })
          .join('');
      }
    }
    $('#cfProxy').checked = settings.proxy;
    $('#cfHelp').innerHTML =
      ({
        local: preset ? '使用一張參考圖。測試連線後選擇模型。' : '使用本機已啟動的引擎。',
        openai: '在 <a href="https://platform.openai.com/api-keys" target="_blank" rel="noopener">platform.openai.com/api-keys</a> 建立金鑰；gpt-image-1 需要已驗證的組織。',
        gemini: '在 <a href="https://aistudio.google.com/apikey" target="_blank" rel="noopener">Google AI Studio</a> 免費獲取 API Key（AIza 開頭）。',
        seedream: '在 <a href="https://console.volcengine.com/ark" target="_blank" rel="noopener">火山方舟控制檯</a> 開通 Seedream 模型並建立 API Key；會自動走本站代理。',
      })[settings.prov] || '';
    relayFields();
    $('#cfMsg').textContent = '';
    $('#cfMsg').className = 'fine';
  }

  function cfgRead() {
    const prov = $('[name=prov]:checked').value;
    const settings = {
      prov,
      base: $('#cfBase').value.trim(),
      key: $('#cfKey').value.trim(),
      model: $('#cfModel').value.trim(),
      field: $('#cfField').value,
      jsonField: $('#cfJsonField').value,
      geminiAuth: $('#cfGeminiAuth').value,
      sizeMode: $('#cfSizeMode').value,
      responseFormat: $('#cfResponseFormat').value,
      proto: $('#cfProto').value,
      proxy: $('#cfProxy').checked,
    };
    if (prov === 'local' && localPreset) settings.checkpoint = $('#cfCheckpoint').value;
    return settings;
  }

  const dialogOpeners = new WeakMap();
  function openDialog(dialog, focusEl, opener = document.activeElement) {
    dialogOpeners.set(dialog, opener);
    dialog.hidden = false;
    document.body.style.overflow = 'hidden';
    focusEl.focus({ preventScroll: true });
  }
  function closeDialog(dialog) {
    dialog.hidden = true;
    document.body.style.overflow = '';
    const opener = dialogOpeners.get(dialog);
    dialogOpeners.delete(dialog);
    if (opener?.isConnected) opener.focus({ preventScroll: true });
  }

  const supportsTextSecurity = () => typeof CSS !== 'undefined' && typeof CSS.supports === 'function'
    && CSS.supports('-webkit-text-security', 'disc');
  function setKeyMasked(masked) {
    const k = $('#cfKey');
    const useCssMask = supportsTextSecurity();
    k.classList.toggle('key-mask', masked && useCssMask);
    k.type = masked && !useCssMask ? 'password' : 'text';
    $('#cfEye').textContent = masked ? '顯示' : '隱藏';
  }

  function cfgOpen() {
    setKeyMasked(true);
    cfgFill(cfg);
    openDialog($('#cfg'), $('[name=prov]:checked'));
  }
  const cfgClose = () => {
    cancelConnectionCheck();
    const k = $('#cfKey');
    k.type = 'text';
    k.classList.add('key-mask');
    closeDialog($('#cfg'));
  };

  $('#wbCfg').onclick = cfgOpen;
  $('#wbCfg2').onclick = cfgOpen;
  $('#cfgX').onclick = cfgClose;
  $('#cfg').addEventListener('click', e => { if (e.target.id === 'cfg') cfgClose(); });
  $$('[name=prov]').forEach(r => {
    r.onchange = () => {
      const draft = cfgRead();
      if (draft.prov === cfg.prov) cfgFill(cfg);
      else cfgFill({ ...draft, base: '', key: '', model: '', proxy: draft.prov === 'seedream' });
      if (draft.prov === 'seedream') msg('火山方舟介面不允許瀏覽器跨域，已開啟本站代理');
    };
  });
  $('#cfProto').onchange = relayFields;
  for (const input of [$('#cfBase'), $('#cfModel'), $('#cfProto')]) {
    input.addEventListener('input', () => {
      $$('#cfPresets .on').forEach(el => el.classList.remove('on'));
    });
  }
  $('#cfPresets')?.addEventListener('click', e => {
    const btn = e.target.closest('[data-preset]');
    if (!btn) return;
    const preset = relayPresets.find(p => p.id === btn.dataset.preset);
    if (!preset) return;
    cancelConnectionCheck();
    const previous = $('#cfBase').value.trim();
    if (preset.base || relayPresets.some(p => p.base && p.base === previous)) {
      if (previous !== preset.base) $('#cfKey').value = '';
      $('#cfBase').value = preset.base;
    }
    $('#cfProto').value = preset.proto;
    $('#cfModel').value = preset.model;
    $('#cfProxy').checked = !!preset.proxy;
    $('#cfField').value = defaultConfig.field;
    $('#cfJsonField').value = defaultConfig.jsonField;
    $('#cfGeminiAuth').value = defaultConfig.geminiAuth;
    $('#cfSizeMode').value = defaultConfig.sizeMode;
    $('#cfResponseFormat').value = defaultConfig.responseFormat;
    relayFields();
    $$('#cfPresets [data-preset]').forEach(el => el.classList.toggle('on', el === btn));
    if (preset.base) {
      msg(`已應用 ${preset.label} 預設，請填入 API Key`);
    } else {
      msg(`已應用 ${preset.label} 預設，請填入你的中轉 Base URL 與 API Key`);
      if (!$('#cfBase').value.trim()) $('#cfBase').focus({ preventScroll: true });
    }
  });
  $('#cfEye').onclick = () => {
    const k = $('#cfKey');
    const currentlyMasked = k.type === 'password' || k.classList.contains('key-mask');
    setKeyMasked(!currentlyMasked);
  };
  $('#cfSave').onclick = () => {
    const next = cfgRead();
    const error = configError(next);
    if (error) return msg(error, 1);
    try {
      localStorage.setItem('wbCfg', JSON.stringify(next));
    } catch {
      return msg('無法儲存設定，請檢查瀏覽器儲存許可權', 1);
    }
    Object.assign(cfg, next);
    render();
    cfgClose();
    toast('API 設定已儲存在本機');
  };
  $('#cfClr').onclick = () => {
    cancelConnectionCheck();
    cfg.key = '';
    $('#cfKey').value = '';
    render();
    try {
      localStorage.setItem('wbCfg', JSON.stringify(cfg));
      msg('已從本機清除金鑰');
    } catch {
      msg('當前頁面已清除金鑰，瀏覽器儲存未能更新', 1);
    }
  };

  function msg(text, bad) {
    const m = $('#cfMsg');
    m.textContent = text;
    m.className = 'fine ' + (bad ? 'bad' : 'good');
  }
  $('#cfg').addEventListener('input', () => {
    cancelConnectionCheck();
    $('#cfMsg').textContent = '';
  });

  $('#cfTest').onclick = async () => {
    const settings = cfgRead();
    cancelConnectionCheck();
    if (settings.prov !== 'local') {
      if (!settings.key) return msg('請先填寫 API Key', 1);
      const invalid = configError(settings);
      if (invalid) return msg(invalid, 1);
    }
    const check = new AbortController();
    connectionCheck = check;
    msg('正在連線…');
    try {
      if (settings.prov !== 'local') {
        const result = await testConnection(settings, modelOf(settings), check.signal);
        if (!check.signal.aborted) msg(result);
        return;
      }
      const reply = await fetch('/api/local/status', { headers: { 'x-posewear-local': '1' }, signal: check.signal });
      if (localPreset && reply.status === 503) throw Error('無法連線本機 ComfyUI。請先啟動服務，再測試連線。');
      if (!reply.ok) throw Error(await reply.text());
      const status = await reply.json();
      if (check.signal.aborted) return;
      if (localPreset) {
        checkpoints = status.checkpoints;
        showCheckpoints($('#cfCheckpoint').value, checkpoints);
        if (!checkpoints.length) return msg('ComfyUI 中還沒有可用的 checkpoint', 1);
      }
      msg('本機引擎已連線');
    } catch (error) {
      if (!check.signal.aborted) msg(settings.prov === 'local' ? error.message : nice(error), 1);
    } finally {
      if (connectionCheck === check) connectionCheck = null;
    }
  };

  const p2 = n => String(n).padStart(2, '0');
  const stamp = d => `${d.getFullYear()}${p2(d.getMonth() + 1)}${p2(d.getDate())}-${p2(d.getHours())}${p2(d.getMinutes())}`;

  // ---------- Generation Pipeline ----------
  let tick;
  let done = 0;
  let total = 1;
  const pending = [];
  let nextBatchId = 0;
  // One durable row per image, including images in a multi-pose batch. Only the
  // live queue holds credentials and upload blobs while a task is pending.
  const liveTasks = new Map();
  const newId = () => Array.from(crypto.getRandomValues(new Uint8Array(10)), n => n.toString(16).padStart(2, '0')).join('');
  const tabId = (() => {
    try { return sessionStorage.pwTaskTab ||= newId(); } catch { return newId(); }
  })();
  let lastTime = 0;
  function newTask(batch, job, settings) {
    lastTime = Math.max(lastTime + .001, Date.now() + Math.random());
    return {
      t: lastTime, localId: 'pw-' + newId(), owner: tabId,
      prov: settings.prov, model: modelOf(settings), mode: batch.mode,
      label: job.label, prompt: job.prompt, orig: job.soft ? job.original : null,
      neutral: job.soft, ratio: batch.ar, lang: batch.lang,
    };
  }

  function taskOrigin(settings) {
    try { return new URL(settings.base || PROV[settings.prov].base).origin; }
    catch { return ''; }
  }

  function taskChanged() {
    const badge = $('#taskCount');
    badge.hidden = !liveTasks.size;
    badge.textContent = liveTasks.size || '';
    const first = liveTasks.values().next().value;
    $('#wbTaskLink').title = first?.taskId || first?.localId || '';
    window.HIS?.tasksChanged();
  }

  function track(task, state) {
    task.taskState = state;
    if (state === 'queued' || state === 'running') {
      liveTasks.set(task.t, task);
      // Persist resumable async tasks (carrying a provider taskId).
      if (task.taskId) {
        save({ ...task }).catch(() => toast('無法儲存任務記錄，請檢查瀏覽器儲存許可權'));
      }
    } else {
      liveTasks.delete(task.t);
      if (state === 'failed' || state === 'cancelled') {
        // Never retain failed or cancelled tasks in generation history.
        removeRec(task.t).catch(() => {});
      } else if (task.taskId || state === 'unsaved') {
        save({ ...task }).catch(() => toast('無法儲存任務記錄，請檢查瀏覽器儲存許可權'));
      }
    }
    taskChanged();
  }

  function resumeTask(task) {
    if (!task.taskId || task.after || liveTasks.has(task.t)) return;
    if (!configured() || cfg.prov !== task.prov || !task.origin || taskOrigin(cfg) !== task.origin) {
      toast('請先切換到原來的服務商和 API 地址');
      return;
    }
    const job = { prompt: task.prompt, original: task.orig || task.prompt, set: [], soft: task.neutral, label: task.label };
    const batch = { jobs: [job], mode: task.mode, ar: task.ratio, lang: task.lang,
      persons: [], garments: [], exprs: [], extraRefs: [] };
    return submit({ quick: true, retry: batch, resume: { ...task, owner: tabId } });
  }

  const stage = text => { $('#wbStage1').textContent = text; };

  function busy(on) {
    const panel = $('#wbBusy');
    const progress = $('#wbProg');
    panel.hidden = !on;
    clearInterval(tick);
    $('#wbAction').textContent = on ? '加入佇列' : '生成圖片';
    updateStart();
    if (!on) return;
    const started = Date.now();
    const update = () => {
      progress.max = total;
      if (total > 1) progress.value = done;
      else progress.removeAttribute('value');
      $('#wbTime').textContent = Math.floor((Date.now() - started) / 1000) + ' 秒' + (total > 1 ? ` · 已完成 ${done} / ${total}` : '');
    };
    update();
    tick = setInterval(update, 1000);
  }

  let retryBatch = null;

  function queueStatus() {
    $('#wbQueued').textContent = pending.length ? window.PWLocale.t('排隊中') + ' ' + pending.length : '';
    $('#wbStop').textContent = pending.length ? '全部取消' : '取消';
  }

  function settle(entry) {
    const { outcome } = entry;
    entry.state = outcome.cancelled ? 'cancelled' : outcome.errs.length ? 'failed' : 'completed';
    for (const task of entry.tasks) {
      if (liveTasks.has(task.t)) track(task, outcome.cancelled ? 'cancelled' : 'failed');
    }
    // Retaining a handle should not retain credentials or a second copy of the draft.
    entry.settings = entry.batch = entry.opts = entry.controller = entry.tasks = null;
    entry.resolve(outcome);
  }

  function cancelBatch(entry) {
    if (entry.state === 'running') entry.controller.abort();
    if (entry.state !== 'queued') return;
    pending.splice(pending.indexOf(entry), 1);
    entry.outcome.cancelled = true;
    settle(entry);
    queueStatus();
  }

  function stopAll() {
    for (const entry of [...pending]) cancelBatch(entry);
    W.busy?.abort();
  }

  // Only the active batch prepares references. Queued batches retain the selection,
  // prompt and settings captured at submission, even if the editor changes.
  async function startNext() {
    if (W.busy || !pending.length) return;
    const entry = pending.shift();
    W.busy = entry.controller;
    entry.state = 'running';
    queueStatus();
    try {
      await executeBatch(entry);
    } catch (error) {
      entry.outcome.errs.push(error);
      if (!entry.opts.quick) toast(nice(error));
    } finally {
      W.busy = null;
      settle(entry);
      if (pending.length) startNext();
      else busy(false);
    }
  }

  function jobBatch(opts) {
    const state = opts.selection ? selectionState(opts.selection, opts.lang) : { ...W };
    const mode = state.persons.length && state.garments.length ? state.mode : 'gen';
    const persons = state.persons.map(p => ({ ...p }));
    const garments = state.garments.map(g => ({ ...g }));
    const exprs = state.exprs.map(e => ({ ...e }));
    const poses = state.poses.map(p => ({ ...p }));
    const groups = poseGroups(poses);
    const split = !opts.quick && groups.length > 1 && state.bm === 'each';
    const sets = split ? groups : [poses];
    const count = Number(opts.n || $('#wbN').value) || 1;
    const custom = opts.prompt ?? (!opts.selection && W.dirty ? $('#wbPrompt').value.trim() : null);
    const ar = opts.ar || $('#wbAR').value;

    const jobs = [];
    for (const set of sets) {
      const original = custom || compose(set, state);
      const soft = garments.length > 0 && $('#wbNeutral').checked && !isAdultJob(garments, [...set, ...exprs, ...state.extraRefs]);
      const prompt = soft ? neutralize(original, state.pl) : original;
      const label = poseGroups(set)
        .map(([ref]) => {
          const item = ref.k ? A.ITEMS[ref.k] : null;
          if (!item) return ref.name || '自定義姿勢';
          const view = item.angles[ref.ai ?? item.ai];
          return `${item.zh} · ${view.zh}`;
        })
        .join(' / ');
      for (let i = 0; i < count; i++) jobs.push({ set, prompt, original, soft, label });
    }
    return {
      jobs,
      persons,
      garments,
      exprs,
      extraRefs: orderedExtraRefs(state.extraRefs).map(ref => ({ ...ref })),
      mode,
      ar,
      lang: state.pl,
      bm: state.bm,
    };
  }

  function recordInputs(batch, job, imgs) {
    const ref = item => ({ k: item.k, ai: item.ai });
    return {
      persons: batch.persons.map((p, i) => ({ k: p.k, w: p.w, h: p.h, ...(i ? { blob: imgs[i] } : {}) })),
      garments: batch.garments.map(g => (g.kind === 'file' ? { name: g.name, blob: g.blob } : ref(g))),
      poses: job.set.map(p => (p.kind === 'file' ? { kind: 'file', type: 'pose', name: p.name, blob: p.blob } : ref(p))),
      exprs: batch.exprs.map(ref),
      extraRefs: batch.extraRefs.map(x => (x.kind === 'file' ? { kind: 'file', type: x.type, name: x.name, blob: x.blob } : ref(x))),
      ar: batch.ar,
      lang: batch.lang,
      bm: batch.bm,
    };
  }

  function submit(opts = {}) {
    const outcome = { got: [], errs: [], warns: [], unsaved: 0, cancelled: false };
    const rejected = () => ({ id: null, state: 'failed', result: Promise.resolve(outcome), cancel() {} });
    if (!opts.quick && !opts.retry) {
      const need = updateStart();
      if (need.length) { toast('請先' + need.join('、')); return rejected(); }
    }
    const batch = opts.retry || jobBatch(opts);
    if (!batch.jobs[0].original.trim()) { outcome.errs.push(Error('選擇素材或輸入提示詞')); return rejected(); }
    if (!configured()) { toast('請先配置你的 API'); cfgOpen(); outcome.nokey = true; return rejected(); }
    const invalid = configError(cfg);
    if (invalid) { outcome.errs.push(Error(invalid)); cfgOpen(); msg(invalid, 1); return rejected(); }
    const entry = {
      batch, opts, outcome, settings: { ...cfg }, controller: new AbortController(), state: 'queued',
      tasks: opts.resume ? [opts.resume] : batch.jobs.map(job => newTask(batch, job, cfg)),
    };
    for (const task of entry.tasks) track(task, 'queued');
    const result = new Promise(resolve => { entry.resolve = resolve; });
    const handle = {
      id: ++nextBatchId, result, taskIds: entry.tasks.map(task => task.localId),
      get state() { return entry.state; },
      cancel: () => cancelBatch(entry),
    };
    pending.push(entry);
    if (W.busy) queueStatus();
    else startNext();
    return handle;
  }

  const run = opts => submit(opts).result;

  async function executeBatch({ batch, settings, controller, opts, outcome, tasks }) {
    const signal = controller.signal;
    if (!opts.quick) {
      retryBatch = null;
      $('#wbErr').hidden = true;
      $('#wbWarn').hidden = true;
    }
    done = 0;
    total = batch.jobs.length;
    busy(true);
    stage('正在準備素材…');

    const warnings = new Set();
    const failed = [];
    const retained = opts.retry?.retained || [];
    const blobs = new Map();
    const imageFor = item => {
      if (!blobs.has(item)) blobs.set(item, assetBlob(item, signal));
      return blobs.get(item);
    };

    let next = 0;
    const worker = async () => {
      while (next < batch.jobs.length && !signal.aborted) {
        const task = tasks[next];
        const job = batch.jobs[next++];
        track(task, 'running');
        try {
          const items = [...batch.persons, ...batch.garments, ...job.set, ...batch.exprs, ...batch.extraRefs];
          const imgs = await Promise.all(items.map(imageFor));
          signal.throwIfAborted();
          stage(total > 1 ? `模型正在繪製… 共 ${total} 張` : '模型正在繪製…');
          W.lastSent = job.prompt;

          const request = new AbortController();
          const cancel = () => request.abort();
          signal.addEventListener('abort', cancel, { once: true });
          let timedOut = false, taskId = opts.resume?.taskId;
          let result;
          const timeout = () => { timedOut = true; request.abort(); };
          let timer = setTimeout(timeout, window.__TMO || (taskId ? 600000 : 180000));
          try {
            result = await generateImage({
              resumeTaskId: taskId,
              images: imgs,
              prompt: job.prompt,
              signal: request.signal,
              ratio: batch.ar,
              settings,
              onTask(id) {
                taskId = id;
                if (!settings.key || !id.includes(settings.key)) {
                  task.taskId = id;
                  task.origin = taskOrigin(settings);
                  track(task, 'running');
                }
                clearTimeout(timer);
                timer = setTimeout(timeout, window.__TMO || 600000);
                stage('正在查詢生圖任務…');
              },
              model: modelOf(settings),
              checkpoint: localPreset ? settings.checkpoint : null,
            });
            request.signal.throwIfAborted();
          } catch (error) {
            if (taskId && !signal.aborted && !error.safe) {
              const detail = timedOut ? window.PWLocale.t('任務查詢超時') : nice(error);
              const id = settings.key ? taskId.split(settings.key).join('***') : taskId;
              throw Error(window.PWLocale.t('請先在服務商後臺核對任務，避免重複提交。') + ' ' + id + '\n' + detail);
            }
            if (timedOut && !signal.aborted) {
              const e = Error('timeout');
              e.zh = '等了 3 分鐘還沒有返回。服務商可能正忙，稍後點「重試」。';
              throw e;
            }
            throw error;
          } finally {
            clearTimeout(timer);
            signal.removeEventListener('abort', cancel);
          }

          if (result.warn) warnings.add(result.warn);
          const { taskState, owner, origin, ...metadata } = task;
          const rec = {
            ...metadata, completedAt: Date.now(),
            before: batch.persons.length ? imgs[0] : null,
            after: result.blob,
            inputs: opts.resume ? null : recordInputs(batch, job, imgs),
          };
          outcome.got.push(rec);
          try {
            await save(rec);
            liveTasks.delete(task.t);
            taskChanged();
          } catch {
            outcome.unsaved++;
            track(task, 'unsaved');
          }
          if (!opts.quick) {
            setResults([...retained, ...outcome.got]);
            show(W.results.length - 1);
          }
        } catch (error) {
          if (signal.aborted) break;
          track(task, 'failed');
          error.sent = job.prompt;
          outcome.errs.push(error);
          failed.push(job);
        } finally {
          done++;
          try { opts.onTick?.(done, total); } catch (error) { console.error(error); }
        }
      }
    };

    await Promise.all(Array.from({ length: Math.min(2, batch.jobs.length) }, worker));
    outcome.cancelled = signal.aborted;
    if (outcome.unsaved) warnings.add('生成完成，部分圖片未能存入生成記錄，請先下載。');
    if (outcome.got.length) hist();
    if (signal.aborted) {
      toast('已取消生成');
    } else if (failed.length && pending.length) {
      toast('生成失敗：' + nice(outcome.errs[0]).split('\n')[0]);
    } else if (outcome.got.length) {
      toast(outcome.unsaved ? '記錄儲存失敗，請先下載' : outcome.got.length > 1 ? `完成 ${outcome.got.length} 張` : '生成完成');
    }
    if (!opts.quick && failed.length) {
      retryBatch = { ...batch, jobs: failed, retained: [...retained, ...outcome.got] };
      const error = outcome.errs.find(e => e.safe) || outcome.errs[0];
      errBox(error, retained.length || outcome.got.length ? `${failed.length} 張生成失敗` : '', batch.garments.length > 0);
    }
    outcome.warns = [...warnings];
    if (!opts.quick && warnings.size) {
      $('#wbWarn').hidden = false;
      $('#wbWarn').textContent = outcome.warns.join(' ');
    }
  }

  function errBox(e, head, hasGarment) {
    const el = $('#wbErr');
    el.hidden = false;
    el.classList.toggle('safe', !!e.safe);
    if (e.safe) {
      const safety = e.safe;
      const where = safety.where === 'in' ? '提交的參考圖' : safety.where === 'out' ? '生成結果' : '本次請求';
      const reason = safety.cats.map(cat => esc(window.PWLocale.t(cat))).join(' · ');
      const edit = hasGarment
        ? '<button class="sm ghost" data-ef="cos">換一套服裝</button>'
        : '<button class="sm ghost" data-ef="prompt">編輯提示詞</button>';
      const detail =
        e.raw +
        (safety.rid && !e.raw.includes(safety.rid) ? '\nrequest id: ' + safety.rid : '') +
        (e.sent ? `\n\n${window.PWLocale.t('實際傳送的提示詞')}\n${e.sent}` : '');
      el.innerHTML =
        `<b>${head ? esc(head) + ' · ' : ''}<span>被服務商的安全稽覈攔下了</span></b>` +
        `<p>${esc(PROV[cfg.prov].name)} · <span>${where}</span>${reason ? ' · ' + reason : ''}</p>` +
        `<div class="row"><button class="sm" data-ef="prov">換服務商重試</button>${edit}<button class="sm ghost" id="wbRetry">重試</button></div>` +
        `${hasGarment && !neutralOn() ? '<button class="sm" data-ef="neutral">開啟減少誤攔截後重試</button>' : ''}` +
        `<details class="raw"><summary>檢視原始資訊</summary><pre>${esc(detail)}</pre><button class="sm ghost" data-ef="copy">複製</button></details>`;
      return;
    }
    el.innerHTML =
      `<b>${head || '生成失敗'}</b>` +
      `<p>${esc(nice(e)).replace(/\n/g, '<br>')}</p>` +
      `<div class="row"><button class="sm" id="wbRetry">重試</button><button class="sm ghost" data-open-cfg>檢查 API 設定</button></div>`;
  }

  $('#wbStage').addEventListener('click', e => {
    const f = e.target.closest('[data-ef]');
    if (f) {
      const action = f.dataset.ef;
      if (action === 'prov') {
        cfgOpen();
        const p = $('#cfg .prov');
        p.scrollIntoView({ block: 'start' });
        p.classList.remove('hl');
        void p.offsetWidth;
        p.classList.add('hl');
        const other = $('[name=prov]:not(:checked)');
        other?.focus();
      } else if (action === 'cos') {
        picker('costume');
      } else if (action === 'prompt') {
        $('#wbPrompt').focus();
      } else if (action === 'neutral') {
        SV('wbNeutral', true);
        $('#wbNeutral').checked = true;
        run();
      } else if (action === 'copy') {
        A.copy(f.previousElementSibling.textContent);
      }
      return;
    }
    if (e.target.id === 'wbRetry' && retryBatch) run({ retry: retryBatch });
    if (e.target.closest('[data-open-cfg]')) cfgOpen();
  });

  $('#wbGo').onclick = () => run();
  $('#wbAgain').onclick = () => run();
  $('#wbStop').onclick = stopAll;

  // ---------- Result Display & Comparison ----------
  function setX(x) {
    $('#wbCmp').style.setProperty('--x', x + '%');
    $('#wbRange').value = x;
  }
  $('#wbRange').oninput = e => setX(e.target.value);

  function show(i, meta) {
    const r = W.results[i];
    if (!r) return;
    W.view = 'result';
    let details = $('#wbSentD');
    if (!details) {
      details = document.createElement('details');
      details.id = 'wbSentD';
      details.className = 'raw sent';
      $('#wbOutAct').after(details);
    }
    details.hidden = !r.prompt;
    details.innerHTML = r.prompt
      ? `<summary>檢視原始資訊${r.neutral ? ' · 已減少誤攔截' : ''}</summary><pre>${esc((r.orig ? '原提示詞：\n' + r.orig + '\n\n實際傳送：\n' : '實際傳送：\n') + r.prompt)}</pre>`
      : '';

    W.ri = i;
    const afterUrl = U(r.after);
    const hasBefore = !!r.before;
    $('#wbAfter').src = afterUrl;
    if (hasBefore) $('#wbBefore').src = U(r.before);
    $('#wbCmp').classList.toggle('solo', !hasBefore || !W.cmp);
    $('#wbCmpT').hidden = !hasBefore;
    $('#wbCmpT').textContent = W.cmp ? '關閉對比' : '前後對比';
    syncCanvasView();
    $('#wbCanvasTitle').textContent = '生成結果';
    $('#wbCanvasRatio').textContent = '';
    $('#wbErr').hidden = true;
    setX(50);
    $('#wbZip').hidden = W.results.length < 2;

    if (!matchMedia('(prefers-reduced-motion: reduce)').matches) {
      $('#wbAfter').animate(
        [{ opacity: 0, transform: 'scale(1.03)', filter: 'blur(8px)' }, { opacity: 1, transform: 'none', filter: 'none' }],
        { duration: 620, easing: 'cubic-bezier(.16,1,.3,1)' }
      );
      if (hasBefore && W.cmp && !W._wig) {
        W._wig = 1;
        const t0 = performance.now();
        const wiggle = t => {
          const p = (t - t0) / 1400;
          if (p >= 1) return setX(50);
          setX(50 + Math.sin(p * Math.PI * 2) * 12 * (1 - p));
          requestAnimationFrame(wiggle);
        };
        setTimeout(() => requestAnimationFrame(wiggle), 500);
      }
    }

    $('#wbMeta').textContent = meta || ((PROV[r.prov] || { name: r.prov }).name + ' · ' + r.model + (r.label ? ' · ' + r.label : ''));
    $('#wbRes').innerHTML = W.results
      .map((x, j) => `<button data-ri="${j}" class="${j === i ? 'on' : ''}"><img src="${U(x.after)}" alt="結果 ${j + 1}"></button>`)
      .join('');
    const rect = $('#wbStage').getBoundingClientRect();
    if (rect.bottom < 0 || rect.top > innerHeight) {
      $('#wbStage').scrollIntoView({ behavior: matchMedia('(prefers-reduced-motion: reduce)').matches ? 'instant' : 'smooth', block: 'nearest' });
    }
  }

  $('#wbRes').onclick = e => { const b = e.target.closest('[data-ri]'); if (b) show(+b.dataset.ri); };
  $('#wbCmpT').onclick = () => { W.cmp = !W.cmp; show(W.ri); };
  $('#wbZip').onclick = async () => {
    if (!window.makeZip) return;
    const ts = stamp(new Date());
    const files = W.results.map((r, i) => ({
      name: `posewear-${r.mode === 'gen' ? 'gen' : 'tryon'}-${ts}-${String(i + 1).padStart(2, '0')}.png`,
      blob: r.after,
    }));
    window.X.dl(await makeZip(files), `posewear-tryon-${ts}.zip`);
    toast(`已打包 ${files.length} 張`);
  };
  $('#cfExp').onclick = () => {
    const notice = '匯出時包含 API Key 嗎？\n確定 = 包含，取消 = 不含金鑰';
    const withKey = confirm(window.PWLocale.t(notice));
    const copyCfg = cfgRead();
    if (!withKey) delete copyCfg.key;
    window.X.dl(
      new Blob([JSON.stringify({ app: '衣姿 PoseWear', type: 'api-config', cfg: copyCfg }, null, 2)], { type: 'application/json' }),
      '衣姿-API設定.json'
    );
    msg('已匯出設定' + (withKey ? '（含金鑰，請妥善保管）' : '（不含金鑰）'));
  };
  $('#cfImp').onclick = () => $('#cfImpF').click();
  $('#cfImpF').onchange = async e => {
    try {
      const parsed = JSON.parse(await e.target.files[0].text());
      const incoming = parsed.cfg || parsed;
      if (!Object.hasOwn(PROV, incoming.prov) || ['base', 'key', 'model', 'checkpoint'].some(k => incoming[k] != null && typeof incoming[k] !== 'string')) {
        throw Error();
      }
      cfgFill({ ...defaultConfig, ...incoming, key: incoming.key || '' });
      msg('已讀入設定，點選儲存後生效');
    } catch {
      msg('匯入失敗：檔案格式不正確', 1);
    }
    e.target.value = '';
  };
  function downloadResult(idx) {
    const r = W.results[idx];
    if (!r) return;
    const link = document.createElement('a');
    link.href = U(r.after);
    link.download = `posewear-${r.mode === 'gen' ? 'gen' : 'tryon'}-${stamp(new Date(r.t || Date.now()))}-${String(idx + 1).padStart(2, '0')}.png`;
    link.click();
  }
  $('#wbDl').onclick = () => downloadResult(W.ri);
  async function useResultAsPerson(idx) {
    const r = W.results[idx];
    if (!r) return;
    const x = await toJpeg(U(r.after), 1536);
    W.persons = [{ blob: x.blob, url: URL.createObjectURL(x.blob), w: x.w, h: x.h }];
    W.view = 'board';
    render();
    toast('已將結果設為新的人物照片');
  }
  $('#wbUse').onclick = () => useResultAsPerson(W.ri);

  // ---------- IndexedDB Local History ----------
  let dbPromise;
  const openDB = () =>
    (dbPromise ||= new Promise((resolve, reject) => {
      const req = indexedDB.open('lk-studio', 1);
      req.onupgradeneeded = () => req.result.createObjectStore('h', { keyPath: 't' });
      req.onsuccess = () => resolve(req.result);
      req.onerror = () => reject(req.error);
    }));

  const tx = async (mode, fn) => {
    const db = await openDB();
    return new Promise((resolve, reject) => {
      const t = db.transaction('h', mode);
      const store = t.objectStore('h');
      const query = fn(store);
      t.oncomplete = () => resolve(query && query.result);
      t.onerror = () => reject(t.error);
    });
  };

  const removeRec = t => tx('readwrite', store => store.delete(t));
  const dropTask = rec => !rec.after && (rec.taskState === 'failed' || rec.taskState === 'cancelled');

  async function save(rec) {
    await tx('readwrite', store => {
      store.put(rec);
      const query = store.getAll();
      query.onsuccess = () => {
        const doneRows = query.result.filter(r => r.after).sort((a, b) => a.t - b.t);
        doneRows.slice(0, -200).forEach(r => store.delete(r.t));
        const taskRows = query.result.filter(r => !r.after && !liveTasks.has(r.t)).sort((a, b) => a.t - b.t);
        taskRows.slice(0, -30).forEach(r => store.delete(r.t));
      };
    });
  }

  async function records() {
    const list = (await tx('readonly', store => store.getAll())) || [];
    const stale = list.filter(dropTask);
    if (stale.length) {
      await tx('readwrite', store => {
        stale.forEach(rec => store.delete(rec.t));
      }).catch(() => {});
      return list.filter(rec => !dropTask(rec));
    }
    return list;
  }

  async function restoreTasks() {
    for (const task of await records()) {
      if (task.owner !== tabId || liveTasks.has(task.t) || !['running', 'queued'].includes(task.taskState)) continue;
      if (task.taskId && configured() && cfg.prov === task.prov && taskOrigin(cfg) === task.origin) {
        resumeTask(task);
      } else if (task.taskId) {
        // A resumable async task whose provider changed cannot safely poll under a different config.
        track(task, 'interrupted');
      } else {
        await tx('readwrite', store => store.delete(task.t));
      }
    }
  }

  let histUrls = [];
  async function hist() {
    let list;
    try {
      list = (await records()).filter(r => r.after);
    } catch {
      $('#wbHist').textContent = '無法讀取生成記錄，請檢查瀏覽器儲存許可權';
      return;
    }
    list.sort((a, b) => b.t - a.t);
    histUrls.forEach(URL.revokeObjectURL);
    histUrls = [];
    const recent = list.slice(0, 30);
    $('#wbHist').innerHTML = recent.length
      ? recent
          .map(r => {
            const url = URL.createObjectURL(r.after);
            histUrls.push(url);
            const titleText = new Date(r.t).toLocaleString('zh-CN') + (r.label ? ' · ' + r.label : '');
            const timeText = new Date(r.t).toLocaleTimeString('zh-CN', { hour: '2-digit', minute: '2-digit' });
            return `<button data-t="${r.t}" title="${esc(titleText)}"><img src="${url}" alt="歷史結果"><span>${r.mode === 'gen' ? '生圖' : '試穿'} · ${esc(timeText)}</span><i data-del="${r.t}" aria-label="刪除">×</i></button>`;
          })
          .join('') +
        (list.length > 30 ? `<button class="hist-more" data-go="history" title="檢視全部 ${list.length} 條記錄"><b>全部</b><small>${list.length}條 ↗</small></button>` : '')
      : '';
    W.hist = list;
  }

  $('#wbHist').onclick = async e => {
    const delBtn = e.target.closest('[data-del]');
    if (delBtn) {
      e.stopPropagation();
      const rec = (W.hist || []).find(x => x.t == delBtn.dataset.del);
      await tx('readwrite', s => s.delete(+delBtn.dataset.del));
      await hist();
      window.HIS?.refresh();
      if (rec) {
        toast('已刪除 1 條記錄', async () => {
          await tx('readwrite', s => s.put(rec));
          await hist();
          window.HIS?.refresh();
        });
      }
      return;
    }
    const card = e.target.closest('[data-t]');
    if (!card) return;
    const rec = W.hist.find(x => x.t == card.dataset.t);
    if (rec) {
      setResults([rec]);
      show(0, `${(PROV[rec.prov] || { name: rec.prov }).name} · ${rec.model} · ${new Date(rec.t).toLocaleString('zh-CN')}`);
      $('#wbStage').scrollIntoView({ behavior: matchMedia('(prefers-reduced-motion: reduce)').matches ? 'instant' : 'smooth', block: 'nearest' });
    }
  };
  $('#wbHClr').onclick = async () => {
    const all = (W.hist || []).slice();
    if (!all.length) return toast('還沒有生成記錄');
    await tx('readwrite', s => { all.forEach(r => s.delete(r.t)); });
    await hist();
    window.HIS?.refresh();
    toast(`已清空 ${all.length} 條記錄`, async () => {
      await tx('readwrite', s => { all.forEach(r => s.put(r)); });
      await hist();
      window.HIS?.refresh();
    });
  };

  // ---------- Public Studio Integration API ----------
  const libItem = ref => ({ kind: 'lib', k: ref.k, ai: ref.ai ?? A.ITEMS[ref.k]?.ai });
  const fileItem = (blob, name, type) => ({ kind: 'file', ...(type ? { type } : {}), blob, name, url: URL.createObjectURL(blob) });

  function groupLibraryRefs(refs) {
    const groups = { portrait: [], garment: [], pose: [], expr: [], extra: [] };
    for (const ref of refs) {
      const item = A.ITEMS[ref.k];
      if (A.ok(item)) groups[A.studioSlot(item.type)].push(libItem(ref));
    }
    return groups;
  }

  let initPromise;
  let initialized = false;
  function init() {
    if (!initPromise) {
      initPromise = (async () => {
        const refs = [...(g0.r || []), ...(g0.g || []), ...(g0.p || []), ...(g0.e || []), ...(g0.x || [])]
          .map(saved => (Array.isArray(saved) ? { k: saved[0], ai: saved[1] } : { k: saved }));
        await A.needKeys(refs.map(ref => ref.k));
        const groups = groupLibraryRefs(refs);
        if (!W.persons.length) W.persons = groups.portrait.slice(0, 3).map(libPortrait);
        if (!W.garments.length) W.garments = groups.garment.slice(0, 2);
        if (!W.poses.length) W.poses = groups.pose.slice(0, 6);
        if (!W.exprs.length) W.exprs = groups.expr.slice(0, 1);
        if (!W.extraRefs.length) W.extraRefs = groups.extra;
        initialized = true;
        if (W.dirty && W.autoPrompt == null) W.autoPrompt = compose();
        hist();
      })().catch(error => {
        initPromise = null;
        throw error;
      });
    }
    return initPromise;
  }

  function selectionState(sel, lang) {
    const groups = groupLibraryRefs([
      ...(sel.portrait || []),
      ...(sel.garment || []),
      ...(sel.pose || []),
      ...(sel.expr || []),
      ...(sel.extra || []),
    ]);
    const persons = groups.portrait.slice(0, 1).map(libPortrait);
    const garments = groups.garment.slice(0, 2);
    return {
      ...W,
      extra: '',
      neg: '',
      shot: 'auto',
      charTxt: Object.values(groups).some(items => items.length) ? W.charTxt : '',
      pl: lang ? (lang === 'zh' ? 'zh' : 'en') : W.pl,
      persons,
      garments,
      poses: groups.pose.slice(0, 6),
      exprs: groups.expr.slice(0, 1),
      extraRefs: groups.extra,
      mode: persons.length && garments.length ? 'tryon' : 'gen',
      bm: 'sheet',
    };
  }

  let importVersion = 0;
  async function setSel(sel, extraText, draft) {
    const version = ++importVersion;
    await init();
    if (version !== importVersion) return;
    const state = selectionState(sel);
    W.extraRefs = state.extraRefs;
    W.garments = state.garments;
    W.poses = state.poses;
    W.exprs = state.exprs;
    if (state.persons.length || draft) W.persons = state.persons;
    else W.persons = W.persons.filter(p => !p.k);
    if (draft) {
      setMode(state.mode);
      W.pl = draft.lang;
      W.bm = state.bm;
      SV('wbPl', W.pl);
      SV('wbBm', W.bm);
      $('#wbN').value = draft.count;
      $('#wbAR').value = draft.ratio;
      $('#wbExtra').value = extraText || '';
    } else {
      appendExtra(extraText);
    }
    reprompt(true);
    if (draft?.prompt) {
      $('#wbPrompt').value = draft.prompt;
      W.dirty = true;
    }
    saveDraft();
    render();
    return $('#wbPrompt').value;
  }

  function appendExtra(text) {
    if (!text) return;
    const input = $('#wbExtra');
    if (!input.value.includes(text)) {
      input.value = [input.value.trim(), text].filter(Boolean).join('\n');
      saveDraft();
    }
  }

  function pushExtraRef(ref) {
    if (W.extraRefs.some(r => r.k === ref.k && r.ai === ref.ai)) return;
    const t = refType(ref);
    if (t === 'hair' || t === 'scene') {
      while (W.extraRefs.filter(r => refType(r) === t).length >= HAIR_SCENE_LIMIT) {
        const oldIdx = W.extraRefs.findIndex(r => refType(r) === t);
        if (oldIdx < 0) break;
        const [old] = W.extraRefs.splice(oldIdx, 1);
        if (old?.blob && old.url) URL.revokeObjectURL(old.url);
      }
    }
    W.extraRefs.push(ref);
  }

  async function addSelection(sel, extraText) {
    await init();
    const refs = groupLibraryRefs([
      ...(sel.portrait || []),
      ...(sel.garment || []),
      ...(sel.pose || []),
      ...(sel.expr || []),
      ...(sel.extra || []),
    ]);
    if (refs.garment.length) W.garments = refs.garment.slice(0, 2);
    if (refs.expr.length) W.exprs = refs.expr.slice(0, 1);
    for (const it of refs.pose) {
      if (W.poses.some(p => p.k === it.k)) continue;
      if (W.poses.length >= 6) W.poses.shift();
      W.poses.push(libItem(it));
    }
    for (const it of refs.portrait) {
      if (W.persons.length >= 3) break;
      if (!W.persons.some(p => p.k === it.k)) await addPortrait(it);
    }
    for (const it of refs.extra) {
      pushExtraRef(it);
    }
    appendExtra(extraText);
    render();
  }

  async function pick(it) {
    await init();
    if (it.type === 'pose' || it.type === 'depth') {
      if (!W.poses.some(p => p.k === it.k)) {
        if (W.poses.length >= 6) W.poses.shift();
        W.poses.push(libItem(it));
      }
      toast(`已加入姿勢參考（${W.poses.length} 個）`);
    } else if (it.type === 'portrait') {
      await addPortrait(it);
    } else if (it.type === 'expr') {
      W.exprs = [libItem(it)];
      toast('已加入表情參考（只取神態）');
    } else if (garmentTypes.includes(it.type)) {
      W.garments = [libItem(it)];
      toast('已選為試穿服裝');
    } else {
      pushExtraRef(libItem(it));
      toast('已加入工作臺');
    }
    A.setTab('studio');
  }

  async function restoreRecord(r) {
    await init();
    const inputs = r.inputs;
    const problems = [];
    const garments = inputs?.garments || [];
    const savedRefs = [...garments, ...(inputs?.poses || []), ...(inputs?.exprs || []), ...(inputs?.extraRefs || [])].filter(ref => ref.k);
    const personKeys = (inputs?.persons || []).filter(ref => ref.k).map(ref => ref.k);
    try { await A.needKeys([...personKeys, ...savedRefs.map(ref => ref.k)]); } catch { problems.push('部分素材庫未能載入'); }
    if (savedRefs.some(ref => !A.ITEMS[ref.k])) problems.push('部分參考圖需重選');

    const groups = groupLibraryRefs(savedRefs);
    W.garments = garments.flatMap(g =>
      g.blob
        ? [fileItem(g.blob, g.name)]
        : A.ITEMS[g.k] && A.studioSlot(A.ITEMS[g.k].type) === 'garment'
          ? [libItem(g)]
          : []
    );
    const extraUploads = (inputs?.extraRefs || [])
      .filter(x => x.blob)
      .map(x => fileItem(x.blob, x.name, x.type));
    const savedPoses = inputs?.poses || [];
    W.poses = savedPoses.length
      ? savedPoses.flatMap(p =>
          p.blob
            ? [fileItem(p.blob, p.name, 'pose')]
            : A.ITEMS[p.k] && A.studioSlot(A.ITEMS[p.k].type) === 'pose'
              ? [libItem(p)]
              : []
        )
      : groups.pose;
    W.exprs = groups.expr;
    W.extraRefs = orderedExtraRefs([...groups.extra, ...extraUploads]);
    W.persons = groups.portrait.map(libPortrait);

    const savedPeople = inputs?.persons || (r.before ? [{}] : []);
    for (const [i, p] of savedPeople.entries()) {
      const blob = i ? p.blob : r.before;
      if (!blob) { problems.push('部分人物照片需重選'); continue; }
      let w = p.w;
      let h = p.h;
      if (!w || !h) {
        const image = await createImageBitmap(blob).catch(() => null);
        if (image) { w = image.width; h = image.height; image.close(); }
      }
      W.persons.push({ blob, k: p.k, w: w || '?', h: h || '?', url: URL.createObjectURL(blob) });
    }

    autoMode = false;
    W.mode = r.mode || 'tryon';
    W.pl = inputs?.lang || W.pl;
    W.bm = inputs?.bm || 'each';
    W.shot = 'auto';
    if ($('#wbShot')) $('#wbShot').value = 'auto';
    $('#wbAR').value = inputs?.ar || 'auto';
    $('#wbN').value = '1';
    $('#wbExtra').value = '';
    if ($('#wbNeg')) $('#wbNeg').value = '';
    $('#wbNeutral').checked = !!r.neutral;
    $('#wbPrompt').value = r.orig || r.prompt || '';
    W.dirty = !!$('#wbPrompt').value;
    W.autoPrompt = compose();
    SV('wbMode', W.mode);
    SV('wbPl', W.pl);
    SV('wbBm', W.bm);
    SV('wbShot', W.shot);
    saveDraft();
    if (!inputs) problems.push('舊記錄的服裝和姿勢需重選');
    if (cfg.prov !== r.prov || modelOf() !== r.model) problems.push('請核對當前服務商及模型');
    W.view = 'board';
    render();
    return problems;
  }

  function recipeSnapshot() {
    return {
      mode: W.mode,
      style: W.style,
      shot: W.shot,
      ar: $('#wbAR').value,
      pl: W.pl,
      extra: $('#wbExtra').value.trim(),
      neg: ($('#wbNeg')?.value || '').trim(),
      prompt: W.dirty ? $('#wbPrompt').value : null,
      hasLocalUploads: W.persons.some(p => !p.k) || W.garments.some(g => g.kind !== 'lib') || W.poses.some(p => p.kind === 'file' || !p.k) || W.extraRefs.some(x => x.kind === 'file'),
      refs: {
        r: W.persons.filter(p => p.k).map(p => p.k),
        g: W.garments.filter(g => g.kind === 'lib').map(g => (g.ai == null ? g.k : [g.k, g.ai])),
        p: W.poses.filter(p => p.kind !== 'file' && p.k).map(p => [p.k, p.ai]),
        e: W.exprs.map(e => [e.k, e.ai]),
        x: W.extraRefs.filter(x => x.kind !== 'file' && x.k).map(x => [x.k, x.ai]),
      },
    };
  }

  async function applyStudioRecipe(recipe, { keepCurrentPose = false } = {}) {
    await init();
    const refs = recipe.refs || {};
    const parseEntry = entry => (Array.isArray(entry) ? { k: entry[0], ai: entry[1] } : { k: entry });
    const allRefs = [
      ...(refs.r || []).map(k => ({ k })),
      ...(refs.g || []).map(parseEntry),
      ...(keepCurrentPose ? [] : (refs.p || []).map(parseEntry)),
      ...(refs.e || []).map(parseEntry),
      ...(refs.x || []).map(parseEntry),
    ];
    const keys = allRefs.map(x => x.k).filter(Boolean);
    if (keys.length) await A.needKeys(keys).catch(() => {});
    const groups = groupLibraryRefs(allRefs);
    W.persons = groups.portrait.slice(0, 3).map(libPortrait);
    W.garments = groups.garment.slice(0, 2);
    if (!keepCurrentPose) W.poses = groups.pose.slice(0, 6);
    W.exprs = groups.expr.slice(0, 1);
    W.extraRefs = groups.extra;

    autoMode = false;
    W.mode = recipe.mode === 'tryon' ? 'tryon' : 'gen';
    W.style = STYLES.some(s => s[0] === recipe.style) ? recipe.style : 'keep';
    W.shot = Object.hasOwn(SHOTS, recipe.shot) ? recipe.shot : 'auto';
    W.pl = recipe.pl === 'zh' ? 'zh' : 'en';
    SV('wbMode', W.mode);
    SV('wbStyle', W.style);
    SV('wbShot', W.shot);
    SV('wbPl', W.pl);
    if ($('#wbShot')) $('#wbShot').value = W.shot;
    $('#wbAR').value = recipe.ar || 'auto';
    $('#wbExtra').value = recipe.extra || '';
    if ($('#wbNeg')) $('#wbNeg').value = recipe.neg || '';
    W.view = 'board';
    W.autoPrompt = compose();
    if (recipe.prompt != null && !keepCurrentPose) {
      $('#wbPrompt').value = recipe.prompt;
      W.dirty = true;
    } else {
      W.dirty = false;
    }
    saveDraft();
    render();
  }

  window.PoseWearRecipes?.init({
    snapshot: recipeSnapshot,
    applyRecipe: applyStudioRecipe,
    hasPoses: () => W.poses.length > 0,
  });

  window.PoseWearCanvas?.init({
    openPicker: (type, opener) => picker(type, opener),
    cycleAngle: (slot, index) => {
      const refs = { pose: W.poses, expr: W.exprs, costume: W.garments, other: W.extraRefs }[slot];
      const ref = refs?.[index];
      const item = ref?.k && A.ITEMS[ref.k];
      if (!item?.angles?.length) return;
      ref.ai = ((ref.ai ?? item.ai ?? 0) + 1) % item.angles.length;
      render();
    },
    removeRef: (slot, index) => {
      if (slot === 'person') {
        const [person] = W.persons.splice(index, 1);
        if (person?.blob) URL.revokeObjectURL(person.url);
      } else {
        const refs = { pose: W.poses, expr: W.exprs, costume: W.garments, other: W.extraRefs }[slot];
        const [ref] = refs ? refs.splice(index, 1) : [];
        if (ref?.blob) URL.revokeObjectURL(ref.url);
      }
      render();
    },
    onNotesChange: () => {
      reprompt();
      updateStart();
    },
    generate: () => run(),
    viewResult: idx => show(idx),
    useResultAsPerson,
    downloadResult,
    isBusy: () => !!W.busy,
    getMeta: () => {
      const style = STYLES.find(s => s[0] === W.style) || STYLES[0];
      const shotSelect = $('#wbShot');
      const shotLabel = W.shot && W.shot !== 'auto'
        ? shotSelect?.selectedOptions?.[0]?.textContent || ''
        : '';
      return {
        ar: $('#wbAR').value,
        styleLabel: style[1],
        shotLabel,
        jobs: nJobs(),
        canGo: !missingRequirements().length,
        busy: !!W.busy,
      };
    },
  });

  $('#wbBoardCards')?.addEventListener('keydown', e => {
    const card = e.target.closest('.board-card');
    if (!card || e.target.closest('button')) return;
    if (e.key === 'Enter' || e.key === ' ') {
      e.preventDefault();
      picker(card.dataset.pick, card);
    }
  });

  window.WB={bundle:async()=>{const ex=typeof orderedExtraRefs==='function'?orderedExtraRefs(W.extraRefs):((W.extraRefs||[]));if(!isGen()&&!hasPerson())throw Error('請先上傳人物照片');if(!W.persons.length&&!W.garments.length&&!W.poses.length&&!W.exprs.length&&!ex.length)throw Error('請先選擇服裝或參考素材');const pl0=W.pl;let en,zh;try{W.pl='en';en=compose();W.pl='zh';zh=compose()}finally{W.pl=pl0}const items=[];for(const[i,p]of W.persons.entries())items.push({blob:p.blob||await assetBlob(p),role:'person',name:'person'+(i+1)+'.jpg'});for(const[i,g]of W.garments.entries())items.push({blob:await assetBlob(g),role:'outfit',name:'outfit'+(i+1)+'.jpg'});for(const[i,p]of W.poses.entries())items.push({blob:await assetBlob(p),role:'pose',name:'pose'+(i+1)+'.jpg'});for(const[i,x]of W.exprs.entries())items.push({blob:await assetBlob(x),role:'expression',name:'expression'+(i+1)+'.jpg'});for(const[i,r]of ex.entries()){const rt=typeof refType==='function'?refType(r):(r.type||'other');const role=rt==='hair'?'hair':(rt==='scene'||rt==='light')?'scene':'object';items.push({blob:await assetBlob(r),role,name:role+(i+1)+'.jpg'})}return{en,zh,pl:pl0,custom:W.dirty?$('#wbPrompt').value.trim():'',items}},
    copyStudioBrief,
    async show() {
      try {
        await init();
        render();
        if (!W.results.length) {
          await loadExample();
          if (!allSelectedCount()) requestAnimationFrame(() => window.PoseWearCanvas?.fitToView(false));
        }
      } catch {
        toast('試穿臺選材載入失敗，請重新開啟後再試');
      }
    },
    pick,
    restoreRecord,
    _W: W,
    _cfg: cfg,
    db: {
      tx,
      save,
      hist: async () => (await records()).filter(r => r.after),
      records,
      del: removeRec,
      clear: () => tx('readwrite', s => s.clear()),
      put: r => tx('readwrite', s => s.put(r)),
      refreshHist: hist,
    },
    activeTasks: () => [...liveTasks.values()],
    resumeTask,
    quick: opts => run({ ...opts, quick: true }),
    submit: opts => submit({ ...opts, quick: true }),
    cfgOpen,
    exportBoardPng,
    copyBoardPng,
    formatPrompt,
    nice,
    busy: () => !!W.busy,
    stop: stopAll,
    configured,
    provLabel,
    setSel,
    addSelection,
    selectionPrompt: (sel, lang) => compose(undefined, selectionState(sel, lang)),
    openPicker: (type, sink) => { pkSink = sink; picker(type); },
  };

  restoreTasks().catch(() => toast('無法讀取生成記錄，請檢查瀏覽器儲存許可權'));
  if (document.body.classList.contains('studio')) WB.show();
  if (location.hash === '#studio') {
    const resetScroll = () => scrollTo(0, 0);
    requestAnimationFrame(resetScroll);
    addEventListener('load', () => setTimeout(resetScroll, 0), { once: true });
  }

  addEventListener('keydown', e => {
    const dialog = !$('#pk').hidden
      ? $('#pk')
      : !$('#cfg').hidden
        ? $('#cfg')
        : $('#recipeBox') && !$('#recipeBox').hidden
          ? $('#recipeBox')
          : null;
    if (!dialog) return;
    if (e.key === 'Escape') {
      e.preventDefault();
      e.stopImmediatePropagation();
      if (dialog.id === 'pk') pkClose();
      else if (dialog.id === 'recipeBox') window.PoseWearRecipes?.close();
      else cfgClose();
      return;
    }
    if (e.key !== 'Tab') return;
    const nodes = [...dialog.querySelectorAll('button,input,select,textarea,a[href]')].filter(el => !el.disabled && el.getClientRects().length);
    const first = nodes[0];
    const last = nodes[nodes.length - 1];
    if (e.shiftKey && document.activeElement === first) { e.preventDefault(); last?.focus(); }
    else if (!e.shiftKey && document.activeElement === last) { e.preventDefault(); first?.focus(); }
  }, true);
})();
