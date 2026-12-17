'use strict';

// Browser transports shared by the full studio and the floating workbench.
// Load the same fingerprinted script in dedicated workers. No blob: script or extra build entry.
self.PoseWearImageProviders = (() => {
  const workerURL = typeof document !== 'undefined' && document.currentScript?.src;
  const providers = {
    openai: {
      name: 'OpenAI', base: 'https://api.openai.com/v1', model: 'gpt-image-1',
      models: ['gpt-image-2.5-sunburst', 'gpt-image-2.5-flare', 'gpt-image-2', 'gpt-image-1.5', 'gpt-image-1', 'gpt-image-1-mini', 'dall-e-2']
    },
    gemini: {
      name: 'Gemini', base: 'https://generativelanguage.googleapis.com/v1beta', model: 'gemini-2.5-flash-image',
      models: ['gemini-nano-banana-2.1', 'gemini-3.1-flash-image', 'gemini-3-pro-image', 'gemini-3.1-flash-lite-image', 'gemini-2.5-flash-image', 'gemini-3-pro-image-preview']
    },
    seedream: {
      name: '豆包 Seedream', base: 'https://ark.cn-beijing.volces.com/api/v3', model: 'doubao-seedream-5-5-261028',
      models: ['doubao-seedream-5-5-261028', 'doubao-seedream-5-0-pro-260628', 'doubao-seedream-5-0-flash-260915', 'doubao-seedream-4-5-251128', 'doubao-seedream-4-0-250828']
    },
    custom: {
      name: '自定義中轉', base: '', model: 'gpt-image-1',
      models: ['gpt-image-2.5-sunburst', 'gemini-nano-banana-2.1', 'flux-2-pro', 'flux-2-max', 'qwen-image-2.1', 'qwen-image-edit', 'grok-imagine-image-2.0', 'doubao-seedream-5-5-261028', 'gpt-image-2', 'flux-kontext-pro']
    }
  };

  const relayPresets = [
    { id: 'openai', label: 'OpenAI Images', base: '', proto: 'edits', model: 'gpt-image-1', proxy: false },
    { id: 'xai', label: 'xAI Grok', base: 'https://api.x.ai', proto: 'xai', model: 'grok-imagine-image-2.0', proxy: true },
    { id: 'flux', label: 'FLUX.2 中轉', base: '', proto: 'json', model: 'flux-2-pro', proxy: false },
    { id: 'qwen', label: 'Qwen-Image 編輯', base: '', proto: 'json', model: 'qwen-image-2.1', proxy: false },
    { id: 'gem', label: 'Gemini 中轉', base: '', proto: 'gemini', model: 'gemini-nano-banana-2.1', proxy: false },
    { id: 'localgw', label: '本機閘道器', base: 'http://127.0.0.1:8000/v1', proto: 'edits', model: 'gpt-image-1', proxy: false },
  ];

  const officialHost = /^(api\.openai\.com|generativelanguage\.googleapis\.com|ark\.[a-z0-9-]+\.(volces|bytepluses)\.com)$/;
  const imageSizes = { '2:3': '1024x1536', '3:4': '1024x1536', '9:16': '1024x1536', '1:1': '1024x1024', '4:3': '1536x1024', '16:9': '1536x1024' };
  const seedreamSizes = { auto: '1728x2304', '2:3': '1664x2496', '3:4': '1728x2304', '9:16': '1440x2560', '1:1': '2048x2048', '4:3': '2304x1728', '16:9': '2560x1440' };
  const textOnlyWarning = '當前模型未接收參考圖，本次僅按提示詞生成。';

  function protocol(settings) {
    if (settings.prov === 'openai') return 'edits';
    if (settings.prov === 'custom') return settings.proto;
    return settings.prov;
  }

  function endpoint(settings, path) {
    const url = new URL((settings.base || providers[settings.prov].base).trim());
    const base = url.pathname.replace(/\/+$/, '');
    // Accept a pasted endpoint as well as a root or a versioned gateway prefix.
    const prefix = base.replace(/\/(?:images\/(?:edits|generations)|chat\/completions|models(?:\/[^/]+:generateContent)?)$/, '');
    const versioned = prefix !== base || /\/v\d+(?:beta|alpha)?$/.test(prefix) || settings.prov === 'seedream';
    const version = settings.prov === 'gemini' ? '/v1beta' : '/v1';
    url.pathname = prefix + (versioned ? '' : version) + path;
    url.hash = '';
    return url.href;
  }

  function request(settings, path, options) {
    const url = endpoint(settings, path);
    const headers = new Headers(options.headers);
    if (protocol(settings) === 'gemini' && !(settings.prov === 'custom' && settings.geminiAuth === 'bearer')) headers.set('x-goog-api-key', settings.key);
    else headers.set('Authorization', 'Bearer ' + settings.key);
    if (!settings.proxy) return fetch(url, { ...options, headers });
    headers.set('x-target-url', url);
    if (settings.prov === 'custom' || !officialHost.test(new URL(url).hostname)) headers.set('x-proxy-custom', '1');
    return fetch('/api/proxy', { ...options, headers });
  }

  function redact(text, key) {
    const value = String(text);
    return key ? value.split(key).join('***') : value;
  }

  const safetyReason = /safety system|safety_violations|moderation_blocked|content_policy_violation|content policy|SensitiveContent|sensitive content|PROHIBITED_CONTENT|IMAGE_SAFETY|\bSAFETY\b|BLOCKLIST|SPII|blocked by|內容安全|敏感/i;
  const categories = [
    [/minor|child|CSAM/i, '涉及未成年人'], [/sexual|SEXUALLY_EXPLICIT|nudity|porn|色情/i, '性感/暴露內容'],
    [/violen|gore|血腥|暴力/i, '暴力或血腥'], [/self-?harm/i, '自殘'], [/hate|HATE_SPEECH/i, '仇恨'],
    [/harass/i, '騷擾'], [/illicit|DANGEROUS/i, '危險或違法內容'], [/SPII|personal/i, '個人隱私資訊'],
    [/copyright|RECITATION|trademark/i, '版權內容']
  ];

  function safetyError(message, data, requestId, key) {
    const text = message + ' ' + JSON.stringify(data || '');
    if (!safetyReason.test(text)) return null;
    const error = Error(redact(message || 'safety', key));
    error.safe = {
      cats: categories.filter(([match]) => match.test(text)).map(([, label]) => label),
      where: /InputImage|input image/i.test(text) ? 'in' : /OutputImage|output/i.test(text) ? 'out' : '',
      rid: redact(requestId || text.match(/req_[A-Za-z0-9]+/)?.[0] || '', key)
    };
    error.raw = redact(message.trim(), key) || redact(text, key).slice(0, 600);
    error.zh = '被服務商的安全稽覈攔下了';
    return error;
  }

  const statusMessages = {
    400: '請求引數有誤：模型、畫幅或圖片格式可能不受支援',
    401: '金鑰無效或已過期，請檢查 API Key',
    403: '沒有許可權：金鑰無此模型許可權、賬戶未驗證，或所在地區不受支援',
    404: '地址或模型不存在：請檢查 Base URL 和模型名',
    413: '圖片太大，請換一張更小的照片',
    429: '請求過於頻繁或額度已用完，請稍後再試或檢查賬戶餘額',
    500: '服務商內部錯誤，請稍後重試', 502: '閘道器錯誤（中轉服務不可用）',
    503: '服務暫時不可用，請稍後重試', 504: '服務商響應超時，請重試'
  };

  function apiError(reply, data, settings) {
    const detail = data?.error?.message || data?.message || data?.detail || data?.error || reply.statusText;
    const message = redact(typeof detail === 'string' ? detail : JSON.stringify(detail), settings.key);
    const requestId = data?.error?.request_id || reply.headers.get('x-request-id');
    const blocked = safetyError(message, data, requestId, settings.key);
    if (blocked) {
      blocked.status = reply.status;
      return blocked;
    }
    let reason = statusMessages[reply.status] || '請求失敗（HTTP ' + reply.status + '）';
    const unsupported = message.match(/Argument not supported:\s*(\w+)/i);
    if (/API_KEY_INVALID|API key not valid|invalid api key|Incorrect API key|AuthenticationError|InvalidApiKey/i.test(message + ' ' + JSON.stringify(data))) {
      reason = statusMessages[401];
    } else if (unsupported) {
      reason = '該服務商不支援 ' + unsupported[1] + ' 引數，請檢查「介面協議」設定';
    }
    const error = Error(message);
    error.status = reply.status;
    error.zh = reason + (message ? '\n服務商返回：' + message.slice(0, 300) : '');
    return error;
  }

  function nice(error) {
    if (error.name === 'AbortError') return '已取消';
    if (error instanceof TypeError) return '無法連線到服務商：網路不通，或該地址不允許瀏覽器跨域訪問（CORS）。\n可在 API 設定中開啟「透過本站代理轉發」。';
    return error.zh || error.message || String(error);
  }

  async function testConnection(settings, model, signal) {
    const gemini = protocol(settings) === 'gemini';
    const path = gemini ? '/models/' + encodeURIComponent(model) : '/models';
    const reply = await request(settings, path, { method: 'GET', signal });
    const data = await reply.json().catch(() => null);
    if (!reply.ok) {
      if (settings.prov === 'seedream' && reply.status === 404) {
        if (reply.headers.get('content-type')?.includes('text/html')) {
          throw Error('本站代理未生效（/api/proxy 返回了網頁內容），請稍後再試或聯絡站長');
        }
        return '地址可達，方舟未提供模型列表。請透過生成驗證金鑰與模型。';
      }
      throw apiError(reply, data, settings);
    }
    if (gemini && (data?.name || data?.displayName)) return '連線成功：模型 ' + (data.displayName || model) + ' 可用';
    if (gemini || !Array.isArray(data?.data) || data.data.some(entry => typeof entry?.id !== 'string')) {
      throw Error('介面未返回模型資訊，請檢查 Base URL 與介面協議。');
    }
    const ids = data.data.map(entry => entry.id);
    let message = '連線成功：共 ' + ids.length + ' 個模型';
    if (ids.length) message += ids.includes(model) ? '，包含 ' + model : '，但未找到 ' + model + '（中轉可能不列出，可直接嘗試）';
    return message;
  }

  async function readResponse(job, path, body) {
    const options = { method: 'POST', body, signal: job.signal };
    if (!(body instanceof FormData)) {
      options.headers = { 'Content-Type': 'application/json' };
      options.body = JSON.stringify(body);
    }
    const reply = await request(job.settings, path, options);
    const data = await parseReply(reply, job);
    const info = data?.data?.[0] ?? data?.data;
    const id = info?.task_id || info?.taskId || data?.task_id || data?.taskId;
    if (!id) return data;
    try {
      return await pollTask(job, String(id));
    } catch (error) {
      // Once the service has accepted a task, a failed status check must never trigger another POST.
      error.submitted = true;
      throw error;
    }
  }

  async function parseReply(reply, job) {
    if (reply.ok && /^image\//i.test(reply.headers.get('content-type'))) return reply.blob();
    const data = await reply.json().catch(() => null);
    job.signal.throwIfAborted();
    if (!reply.ok) throw apiError(reply, data, job.settings);
    if (!data) throw Error('介面未返回 JSON 或圖片，請檢查 Base URL 和協議。');
    if (data.error || Number(data.code) >= 400) {
      const status = Number(data.code) >= 400 ? Number(data.code) : 400;
      throw apiError({ status, headers: reply.headers }, data, job.settings);
    }
    return data;
  }

  function base64(blob) {
    return new Promise((resolve, reject) => {
      const reader = new FileReader();
      reader.onload = () => resolve(reader.result.slice(reader.result.indexOf(',') + 1));
      reader.onerror = () => reject(reader.error);
      reader.readAsDataURL(blob);
    });
  }

  async function dataURL(blob) {
    return 'data:' + (blob.type || 'image/jpeg') + ';base64,' + await base64(blob);
  }

  async function resultBlob(data, job) {
    if (data instanceof Blob) return data;
    const result = data?.data ?? data;
    const image = Array.isArray(result) ? result[0] : result?.images?.[0] ?? result;
    const base64 = image?.b64_json || image?.base64;
    const raw = typeof image === 'string' ? image : image?.url;
    const url = base64 ? (/^data:image\//i.test(base64) ? base64 : 'data:image/png;base64,' + base64)
      : Array.isArray(raw) ? raw[0] : raw;
    if (typeof url !== 'string' || !/^(https?:\/\/|data:image\/[\w.+-]+;base64,)/i.test(url)) {
      throw Error('服務商沒有返回圖片資料');
    }
    if (/^data:/i.test(url)) return (await fetch(url, { signal: job.signal })).blob();
    let reply = await fetch(url, { signal: job.signal }).catch(() => null);
    job.signal.throwIfAborted();
    if (!reply?.ok) reply = await fetch('/api/proxy', {
      signal: job.signal, headers: { 'x-target-url': url, 'x-proxy-kind': 'image' }
    }).catch(() => null);
    job.signal.throwIfAborted();
    if (!reply?.ok || !/^(image\/|application\/octet-stream)/i.test(reply.headers.get('content-type') || '')) {
      throw Error('結果圖片下載失敗，請直接開啟：' + redact(url, job.settings.key));
    }
    return reply.blob();
  }

  async function generateLocal(job) {
    const { images, prompt, ratio, checkpoint, signal } = job;
    const form = new FormData();
    form.set('prompt', prompt);
    if (checkpoint) form.set('checkpoint', checkpoint);
    if (ratio !== 'auto') {
      const [width, height] = ratio.split(':').map(Number);
      const unit = 1024 / Math.max(width, height);
      const pixels = n => Math.round(n * unit / 8) * 8;
      form.set('size', pixels(width) + 'x' + pixels(height));
    }
    images.forEach((image, i) => form.append('image[]', image, 'reference-' + (i + 1) + '.jpg'));
    const reply = await fetch('/api/local/generate', { method: 'POST', headers: { 'x-posewear-local': '1' }, body: form, signal });
    if (!reply.ok) throw Error(await reply.text());
    return { blob: await reply.blob() };
  }

  async function generateGemini(job) {
    const parts = [{ text: job.prompt }];
    for (const image of job.images) {
      parts.push({ inline_data: { mime_type: image.type || 'image/jpeg', data: await base64(image) } });
    }
    const generationConfig = { responseModalities: ['TEXT', 'IMAGE'] };
    if (job.ratio !== 'auto') generationConfig.imageConfig = { aspectRatio: job.ratio };
    const data = await readResponse(job, '/models/' + encodeURIComponent(job.model) + ':generateContent', {
      contents: [{ role: 'user', parts }], generationConfig
    });
    if (data instanceof Blob) return { blob: data };
    const candidates = data?.candidates || [];
    const output = candidates.flatMap(candidate => candidate.content?.parts || []);
    const image = output.map(part => part.inlineData || part.inline_data).find(part => part?.data);
    if (image) return { blob: await (await fetch('data:' + (image.mimeType || image.mime_type || 'image/png') + ';base64,' + image.data)).blob() };

    const candidate = candidates[0];
    const reason = data?.promptFeedback?.blockReason || candidate?.finishReason;
    if (reason && /SAFETY|PROHIBITED|BLOCKLIST|SPII|OTHER/i.test(reason)) {
      const ratings = (candidate?.safetyRatings || []).filter(rating => rating.blocked || /HIGH|MEDIUM/.test(rating.probability));
      const detail = [reason, ...ratings.map(rating => rating.category), candidate?.finishMessage].filter(Boolean).join(' ');
      const blocked = safetyError(detail, null, data?.responseId, job.settings.key);
      if (blocked) throw blocked;
    }
    const text = redact(output.map(part => part.text).filter(Boolean).join(' '), job.settings.key);
    throw Error('模型沒有返回圖片' + (reason ? '（' + reason + '，可能觸發了安全策略）' : '') + (text ? '\n模型回覆：' + text.slice(0, 300) : ''));
  }

  async function generations(job, params, images = job.images) {
    const body = { model: job.model, prompt: job.prompt, n: 1, ...params };
    if (images.length) {
      const proto = protocol(job.settings);
      const field = proto === 'json' ? job.settings.jsonField : 'image';
      if (field === 'single' && images.length > 1) throw Error('當前介面僅支援一張參考圖。');
      const urls = await Promise.all(images.map(dataURL));
      if (field === 'single') body.image = urls[0];
      else if (field === 'images' || field === 'image_urls') body[field] = urls;
      else body.image = urls;
    }
    return resultBlob(await readResponse(job, '/images/generations', body), job);
  }

  function waitForPoll(signal) {
    signal.throwIfAborted();
    return new Promise((resolve, reject) => {
      const timer = setTimeout(() => {
        signal.removeEventListener('abort', abort);
        resolve();
      }, 5000);
      function abort() {
        clearTimeout(timer);
        reject(signal.reason);
      }
      signal.addEventListener('abort', abort, { once: true });
    });
  }

  async function pollTask(job, id) {
    if (typeof id !== 'string' || !/^[\w-]{1,128}$/.test(id)) throw Error('無效的任務編號');
    job.onTask?.(id);
    const { signal, settings } = job;
    // Only query the configured API. Never send the key to a returned URL or repeat the POST.
    for (;;) {
      await waitForPoll(signal);
      const reply = await request(settings, '/tasks/' + id, { method: 'GET', signal });
      const data = await parseReply(reply, job);
      const task = data.data ?? data;
      if (task?.status === 'completed') return resultBlob(task.result, job);
      if (['submitted', 'pending', 'queued', 'processing', 'running'].includes(task?.status)) continue;
      const message = redact(task?.error?.message || task?.message || task?.status || '未知任務狀態', settings.key);
      throw safetyError(message, task?.error, id, settings.key) || Error(message);
    }
  }

  async function generateChat(job) {
    const content = [{ type: 'text', text: job.prompt }];
    for (const image of job.images) content.push({ type: 'image_url', image_url: { url: await dataURL(image) } });
    const data = await readResponse(job, '/chat/completions', {
      model: job.model, messages: [{ role: 'user', content }], stream: false
    });
    const message = data?.choices?.[0]?.message;
    const parts = Array.isArray(message?.content) ? message.content : [];
    const image = message?.images?.[0] || parts.find(part => part.image_url);
    const text = typeof message?.content === 'string' ? message.content : parts.map(part => part.text).join(' ');
    const url = image?.image_url?.url || image?.image_url || image?.url ||
      text.match(/!\[[^\]]*\]\(([^)\s]+)\)/)?.[1] || text.trim();
    return { blob: await resultBlob(message ? { url } : data, job) };
  }

  async function generateSeedream(job) {
    const params = { size: seedreamSizes[job.ratio] || seedreamSizes.auto, response_format: 'b64_json', watermark: false };
    if (/seedream-4/.test(job.model)) params.sequential_image_generation = 'disabled';
    try {
      return { blob: await generations(job, params) };
    } catch (error) {
      if (!job.images.length || error.submitted || error.safe || error.status !== 400 || !/image|參考/i.test(error.message)) throw error;
      return { blob: await generations(job, params, []), warn: textOnlyWarning };
    }
  }

  async function generateXai(job) {
    const body = { model: job.model, prompt: job.prompt, n: 1, response_format: 'b64_json' };
    if (job.ratio !== 'auto') body.aspect_ratio = job.ratio;
    const urls = await Promise.all(job.images.slice(0, 5).map(dataURL));
    if (urls.length === 1) body.image = { url: urls[0] };
    if (urls.length > 1) body.images = urls.map(url => ({ url }));
    const path = urls.length ? '/images/edits' : '/images/generations';
    return {
      blob: await resultBlob(await readResponse(job, path, body), job),
      warn: job.images.length > 5 ? 'xAI 參考圖最多 5 張，已只傳送前 5 張。' : ''
    };
  }

  async function edits(job, size, field) {
    const form = new FormData();
    const single = job.model === 'dall-e-2';
    form.set('model', job.model);
    form.set('prompt', job.prompt);
    const images = single ? job.images.slice(0, 1) : job.images;
    images.forEach((image, i) => form.append(field, image, 'ref-' + (i + 1) + '.jpg'));
    form.set('n', '1');
    if (size) form.set('size', single && size === 'auto' ? '1024x1024' : size);
    if (job.settings.prov === 'custom' && job.settings.responseFormat) form.set('response_format', job.settings.responseFormat);
    return resultBlob(await readResponse(job, '/images/edits', form), job);
  }

  async function generateOpenAI(job) {
    const custom = job.settings.prov === 'custom';
    const mode = custom && job.settings.sizeMode;
    const size = mode === 'omit' ? undefined : mode === 'ratio' ? job.ratio
      : imageSizes[job.ratio] || (/^gpt-image/.test(job.model) ? 'auto' : '1024x1024');
    const params = { size };
    if (custom && job.settings.responseFormat) params.response_format = job.settings.responseFormat;
    if (protocol(job.settings) === 'json' || !job.images.length) return { blob: await generations(job, params) };
    const field = job.settings.prov === 'custom' ? job.settings.field : 'image[]';
    try {
      return { blob: await edits(job, size, field) };
    } catch (error) {
      // 只對「圖片欄位名不對」這一種已知情況換欄位重試一次；其餘錯誤直接報出，不靜默換協議或丟參考圖
      if (error.name === 'AbortError' || error.submitted || error.safe || error.status !== 400 ||
          !/(?:missing|required|unknown|unexpected|unrecognized|field|parameter).{0,40}\bimage\b|\bimage(?:\[\])?['" ]*(?:field|is required|is missing)|圖片欄位/i.test(error.message) ||
          /safety|moderation|reject|gpt-image/i.test(error.message)) throw error;
      const alternate = field === 'image[]' ? 'image' : 'image[]';
      return { blob: await edits(job, size, alternate), warn: '已自動改用另一種圖片欄位名重試成功。' };
    }
  }

  function execute(job) {
    // A restored task may only query the original provider, never submit another image.
    if (job.resumeTaskId) return pollTask(job, job.resumeTaskId).then(blob => ({ blob }));
    switch (protocol(job.settings)) {
      case 'local': return generateLocal(job);
      case 'gemini': return generateGemini(job);
      case 'seedream': return generateSeedream(job);
      case 'xai': return generateXai(job);
      case 'chat': return generateChat(job);
      default: return generateOpenAI(job);
    }
  }

  // Each running image owns its worker. Termination releases large JSON/base64 buffers
  // and prevents any further polling. The workbench caps concurrency across batches.
  async function generateImage(job) {
    const { signal, onTask, ...input } = job;
    signal.throwIfAborted();
    if (!workerURL || typeof Worker === 'undefined') return execute(job);
    const worker = new Worker(workerURL, { name: 'posewear-image' });
    let abort;
    try {
      return await new Promise((resolve, reject) => {
        abort = () => reject(signal.reason);
        signal.addEventListener('abort', abort, { once: true });
        worker.onerror = event => {
          event.preventDefault();
          reject(Error(event.message || '生圖後臺任務啟動失敗'));
        };
        worker.onmessageerror = () => reject(Error('無法讀取後臺任務結果'));
        worker.onmessage = ({ data }) => {
          if (data.taskId) {
            onTask?.(data.taskId);
          } else if (data.error) {
            const error = data.error.name === 'TypeError' ? new TypeError() : Error();
            reject(Object.assign(error, data.error));
          } else {
            resolve(data.result);
          }
        };
        worker.postMessage(input);
      });
    } finally {
      signal.removeEventListener('abort', abort);
      worker.terminate();
    }
  }

  if (typeof document === 'undefined') {
    self.onmessage = async ({ data }) => {
      const onTask = taskId => self.postMessage({ taskId });
      try {
        const result = await execute({ ...data, signal: new AbortController().signal, onTask });
        self.postMessage({ result });
      } catch (error) {
        const { name, message, status, zh, safe, raw } = error;
        self.postMessage({ error: { name, message: redact(message, data.settings.key), status, zh, safe, raw } });
      }
    };
  }

  return { providers, relayPresets, generateImage, testConnection, nice };
})();
