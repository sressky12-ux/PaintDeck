//! 看懂生圖工作流：槽位偵測、取樣器、SnapRef 與主模型分析。

use super::*;

// ---------------------------------------------------------------- 看懂工作流
/// 主模型的載入節點
#[derive(Debug, Default, Clone, PartialEq)]
pub struct ModelSlot {
    pub node: String,
    /// ckpt_name／unet_name／model_name
    pub key: String,
    /// 這個載入節點也輸出 CLIP（Checkpoint 類：第 1 個輸出）
    pub clip: bool,
    /// 標題寫了 {{model}}
    pub marked: bool,
}

/// 取樣節點（KSampler 類）：有哪些欄位可以套生成頁的值
#[derive(Debug, Default, Clone, PartialEq)]
pub struct SamplerSlot {
    pub node: String,
    pub marked: bool,
    pub steps: bool,
    pub cfg: bool,
    pub sampler_name: bool,
    pub scheduler: bool,
    pub denoise: bool,
}

impl SamplerSlot {
    pub(super) fn field_names(&self) -> Vec<&'static str> {
        [
            (self.steps, "steps"),
            (self.cfg, "cfg"),
            (self.sampler_name, "sampler_name"),
            (self.scheduler, "scheduler"),
            (self.denoise, "denoise"),
        ]
        .into_iter()
        .filter(|(on, _)| *on)
        .map(|(_, k)| k)
        .collect()
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct SnapRefSlot {
    pub n: usize,
    pub reference: String,
    pub strength: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SnapRefSlots {
    pub node: String,
    pub slots: Vec<SnapRefSlot>,
}

#[derive(Debug, Default, Clone, PartialEq)]
pub struct Analysis {
    pub prompt: Vec<(String, String)>,
    pub placeholder: bool,
    pub negative: Vec<(String, String)>,
    pub negative_placeholder: bool,
    pub seeds: Vec<(String, String)>,
    pub sizes: Vec<String>,
    pub outputs: Vec<String>,
    /// 工作流裡 Load Image（含 Load Image (as Mask)）的數量
    pub load_images: usize,
    /// 沒有任何標記的 Load Image 數量
    pub unmarked: usize,
    /// 輸入圖的 Load Image
    pub image: Option<String>,
    /// 標了 {{mask}} 的節點
    pub mask: Option<String>,
    /// 輸入圖那個 Load Image 的 MASK 輸出（第 1 個輸出）有被接去用
    pub image_mask_used: bool,
    /// (編號, 節點)：{{ref1}}、{{ref2}}…
    pub refs: Vec<(usize, String)>,
    /// 標了 {{snapref}} 或符合舊 Anima 匯出規則的節點
    pub snapref: Option<SnapRefSlots>,
    pub model: Option<ModelSlot>,
    pub samplers: Vec<SamplerSlot>,
    /// 所有有數字 denoise 的節點（取樣節點都沒有 denoise 時，圖生圖的重繪幅度改這些：Flux 的 BasicScheduler 這類）
    pub denoise_nodes: Vec<String>,
    /// 工作流原本就有的 LoRA 節點
    pub loras: Vec<String>,
    /// 分析時發現的、要讓使用者知道的事（白話；摘要裡的 warnings）
    pub warnings: Vec<String>,
    /// 寬高、batch_size 如果接的是 Primitive 這類節點：(用到它的節點, 欄位) → 真正放數字的 (節點, 欄位)
    pub redirects: BTreeMap<(String, String), (String, String)>,
    /// 取樣參數分散在別的節點的（SamplerCustom 系：BasicScheduler 的步數、KSamplerSelect 的取樣器、CFGGuider 的 CFG）
    pub chain: Vec<SamplerSlot>,
    /// 圖生圖、局部重繪：輸入圖那條路上第一個取樣節點（或它接的 Scheduler）的重繪幅度所在節點
    pub denoise_path: Vec<String>,
}

/// 某個節點的所有上游（輸入連線一路往上，不含自己）
pub(super) fn ancestors(m: &Nodes, start: &str) -> HashSet<String> {
    let mut seen: HashSet<String> = HashSet::new();
    let mut todo = vec![start.to_string()];
    while let Some(id) = todo.pop() {
        let Some(inp) = m.get(&id).and_then(|n| n["inputs"].as_object()) else { continue };
        for from in inp.values().filter(|v| is_link(v)).filter_map(|v| v[0].as_str()) {
            if seen.insert(from.to_string()) {
                todo.push(from.to_string());
            }
        }
    }
    seen
}

/// 「主要取樣器」：連到輸出那條路上、在潛空間裡取樣的取樣節點（有 latent_image 連線；base、refiner、hires 第二段都算）。
/// FaceDetailer 這類修圖節點是對圖片取樣、不算；路上只剩它們時，取步數最多的
pub(super) fn main_samplers(m: &Nodes, ids: &[String], outputs: &[String]) -> Vec<String> {
    let mut on_path: HashSet<String> = HashSet::new();
    for o in outputs {
        on_path.extend(ancestors(m, o));
    }
    let all: Vec<&String> = ids.iter().filter(|id| on_path.contains(*id) && is_sampler_node(m, id)).collect();
    let latent: Vec<String> = all.iter().filter(|id| input(m, id, "latent_image").is_some_and(is_link)).map(|id| id.to_string()).collect();
    if !latent.is_empty() {
        return latent;
    }
    let steps = |id: &str| input(m, id, "steps").and_then(Value::as_f64).unwrap_or(0.0);
    let best = all.iter().map(|id| steps(id)).fold(0.0, f64::max);
    all.into_iter().filter(|id| steps(id) >= best).map(|id| id.to_string()).collect()
}

/// 取樣節點的 positive（neg＝negative）往回找到的文字欄位：沒有 positive 輸入的（Flux 的 SamplerCustomAdvanced）看它接的 Guider
pub(super) fn sampler_text(m: &Nodes, id: &str, neg: bool) -> Option<Slots> {
    let inp = m.get(id)?.get("inputs")?;
    let via = |inp: &Value, k: &str| inp.get(k).filter(|v| is_link(v)).and_then(|l| l[0].as_str().map(str::to_string));
    let key = if neg { "negative" } else { "positive" };
    if let Some(from) = via(inp, key) {
        return walk_text(m, &from, 0, neg);
    }
    let guider = m.get(&via(inp, "guider")?)?.get("inputs")?;
    let keys: &[&str] = if neg { &["negative"] } else { &["positive", "conditioning"] };
    let from = keys.iter().find_map(|k| via(guider, k))?;
    walk_text(m, &from, 0, neg)
}

pub(super) fn cand_names(m: &Nodes, c: &Cand) -> String {
    c.owners.iter().map(|id| format!("「{}」（#{id}）", label(m.get(id.as_str())))).collect::<Vec<_>>().join("、")
}

/// 正面提示詞放哪：標了 {{prompt}} 的欄位；沒標就從取樣器往回找文字框。
/// 找到好幾組時：只換主要取樣器（main_samplers）用到的；其他取樣器（例如 FaceDetailer 自己的提示詞框）文字跟主要的不同就維持原樣並提醒。
/// 回傳 (欄位, 是不是 {{prompt}} 標記, 提醒)
pub(super) fn find_prompt_slots(m: &Nodes, ids: &[String], main: &[String], optional: bool) -> R<(Slots, bool, Vec<String>)> {
    let mut hits = vec![];
    for id in ids {
        for (k, v) in m[id]["inputs"].as_object().into_iter().flatten() {
            if v.as_str().is_some_and(|s| s.contains(PROMPT)) {
                hits.push((id.clone(), k.clone()));
            }
        }
    }
    if !hits.is_empty() {
        return Ok((hits, true, vec![]));
    }
    let mut cands = text_candidates(m, ids, false, true);
    match cands.len() {
        0 if optional => return Ok((vec![], false, vec![])),
        0 => return Err(format!("找不到要放提示詞的地方：在 ComfyUI 正面提示詞的文字框裡寫上 {PROMPT}，再匯出（API）一次")),
        1 => return Ok((cands.remove(0).slots, false, vec![])),
        _ => {}
    }
    let mut slots: Slots = vec![];
    for t in main.iter().filter_map(|s| sampler_text(m, s, false)) {
        for x in t {
            if !slots.contains(&x) {
                slots.push(x);
            }
        }
    }
    if slots.is_empty() {
        let names: Vec<String> = cands.iter().map(|c| cand_names(m, c)).collect();
        return Err(format!(
            "有好幾個正面提示詞的文字框，不知道要換哪個（{}）：在要換的那個文字框裡寫上 {PROMPT}，再匯出（API）一次",
            names.join("；")
        ));
    }
    let main_texts: Vec<&str> = slots.iter().filter_map(|(id, k)| txt(m, id, k)).map(str::trim).collect();
    let mut warns: Vec<String> = vec![];
    let mut extra: Slots = vec![];
    for c in cands.iter().filter(|c| !c.slots.iter().any(|x| slots.contains(x))) {
        let same = c.slots.iter().all(|(id, k)| txt(m, id, k).is_some_and(|t| main_texts.contains(&t.trim())));
        if same {
            extra.extend(c.slots.iter().cloned()); // 文字一樣：一起換
            continue;
        }
        let name = label(m.get(c.owners[0].as_str())).to_string();
        let w = format!("{name} 的提示詞維持工作流原本的（生成頁的提示詞只換到主要的取樣節點）");
        if !warns.contains(&w) {
            warns.push(w);
        }
    }
    slots.extend(extra);
    Ok((slots, false, warns))
}

/// 負面提示詞放哪：{{negative}}；沒標就從 negative 往回找。好幾組時只換主要取樣器的；判斷不出來就不動
pub(super) fn find_negative(m: &Nodes, ids: &[String], prompt: &[(String, String)], main: &[String]) -> (Slots, bool) {
    let mut hits = vec![];
    for id in ids {
        for (k, v) in m[id]["inputs"].as_object().into_iter().flatten() {
            if v.as_str().is_some_and(|s| s.contains(NEGATIVE)) {
                hits.push((id.clone(), k.clone()));
            }
        }
    }
    if !hits.is_empty() {
        return (hits, true);
    }
    let mut cands: Vec<Cand> = text_candidates(m, ids, true, false);
    cands.retain(|c| !c.slots.iter().any(|x| prompt.contains(x)));
    match cands.len() {
        1 => (cands.remove(0).slots, false),
        0 => (vec![], false),
        _ => {
            let mut slots: Slots = vec![];
            for t in main.iter().filter_map(|s| sampler_text(m, s, true)) {
                for x in t.into_iter().filter(|x| !prompt.contains(x)) {
                    if !slots.contains(&x) {
                        slots.push(x);
                    }
                }
            }
            (slots, false)
        }
    }
}

/// 數字欄位接到別的節點（PrimitiveInt、Int、Seed…）：順著連線找到真正放數字的節點欄位；上游沒有就 None
pub(super) fn num_source(m: &Nodes, link: &Value) -> Option<(String, String)> {
    let from = link.get(0)?.as_str()?;
    let inp = m.get(from)?.get("inputs")?.as_object()?;
    ["value", "int", "seed", "number", "Number", "noise_seed"]
        .iter()
        .find(|k| inp.get(**k).is_some_and(Value::is_number))
        .map(|k| (from.to_string(), (*k).to_string()))
}

/// 輸出節點的層級：0＝SaveImage、1＝其他存圖節點、2＝只預覽的。不是輸出就 None。
/// 有接圖的輸出裡取最前面那一層（有 SaveImage 就只算 SaveImage，同時有 Preview Image 也不會變成兩張）
pub(super) fn output_tier(m: &Nodes, id: &str) -> Option<usize> {
    let c = class(m.get(id));
    if c == "SaveImage" {
        return Some(0);
    }
    if PREVIEWERS.contains(&c) {
        return Some(2);
    }
    let low = c.to_lowercase();
    let guess = low.contains("save") && !NOT_IMAGE_SAVERS.iter().any(|w| low.contains(w)) && input(m, id, "images").is_some();
    (OTHER_SAVERS.contains(&c) || guess).then_some(1)
}

pub(super) fn txt<'a>(m: &'a Nodes, id: &str, k: &str) -> Option<&'a str> {
    input(m, id, k).and_then(Value::as_str)
}

pub(super) fn is_num(m: &Nodes, id: &str, k: &str) -> bool {
    input(m, id, k).is_some_and(Value::is_number)
}

/// 標題裡的 {{ref3}} → [3]
pub(super) fn ref_marks(t: &str) -> Vec<usize> {
    let mut out = vec![];
    let mut rest = t;
    while let Some(i) = rest.find("{{ref") {
        let tail = &rest[i + 5..];
        let digits: String = tail.chars().take_while(char::is_ascii_digit).collect();
        if !digits.is_empty() && tail[digits.len()..].starts_with("}}") {
            if let Some(n) = digits.parse::<usize>().ok().filter(|n| (1..=99).contains(n)) {
                out.push(n);
            }
        }
        rest = tail;
    }
    out
}

pub(super) fn one(mut found: Vec<String>, tag: &str) -> R<Option<String>> {
    match found.len() {
        0 => Ok(None),
        1 => Ok(found.pop()),
        _ => Err(format!("有好幾個標題寫了 {tag} 的 Load Image：只能標一個")),
    }
}

pub(super) fn is_sampler_node(m: &Nodes, id: &str) -> bool {
    SAMPLER_CLASSES.contains(&class(m.get(id)))
        || (is_num(m, id, "steps") && is_num(m, id, "cfg"))
        || title(m.get(id)).contains(SAMPLER)
}

pub(super) fn model_slot(m: &Nodes, id: &str, key: &str, marked: bool) -> ModelSlot {
    // 只有標準的 Checkpoint 載入節點，第 1 個輸出才一定是 CLIP（Eff. Loader、Pipe 類、ImageOnly 的輸出順序不一樣）
    let clip = key == "ckpt_name" && CLIP_LOADERS.contains(&class(m.get(id)));
    ModelSlot { node: id.to_string(), key: key.to_string(), clip, marked }
}

/// 從取樣節點沿著 model（或 guider 再 model）往上游走，找到第一個有模型檔欄位的載入節點
pub(super) fn trace_loader(m: &Nodes, start: &str) -> Option<(String, String)> {
    let mut cur = start.to_string();
    for step in 0..64 {
        let skip = NOT_MAIN_LOADERS.iter().any(|w| class(m.get(&cur)).to_lowercase().contains(w));
        if step > 0 && !skip {
            if let Some(k) = MODEL_KEYS.iter().find(|k| txt(m, &cur, k).is_some()) {
                return Some((cur, k.to_string()));
            }
        }
        let inp = m.get(&cur)?.get("inputs")?.as_object()?;
        let next = ["model", "guider"].iter().find_map(|k| inp.get(*k).filter(|v| is_link(v)))?;
        cur = next[0].as_str()?.to_string();
    }
    None
}

pub(super) fn find_model(m: &Nodes, ids: &[String]) -> R<Option<ModelSlot>> {
    let marked: Vec<&String> = ids.iter().filter(|id| title(m.get(id.as_str())).contains(MODEL)).collect();
    if marked.len() > 1 {
        return Err(format!("有好幾個標題寫了 {MODEL} 的節點：只能標一個"));
    }
    if let Some(id) = marked.first() {
        let Some(key) = MODEL_KEYS.iter().find(|k| txt(m, id, k).is_some()) else {
            return Err(format!(
                "標了 {MODEL} 的節點「{}」沒有放模型檔名的欄位（{}）",
                label(m.get(id.as_str())),
                MODEL_KEYS.join("、")
            ));
        };
        return Ok(Some(model_slot(m, id, key, true)));
    }
    // 沒標：每個取樣節點往上游找，多數決（hires fix 共用同一個模型，refiner 的另一個模型不會搶過去）；同票取編號小的
    let mut votes: Vec<((String, String), usize)> = vec![];
    for id in ids.iter().filter(|id| is_sampler_node(m, id)) {
        if let Some(found) = trace_loader(m, id) {
            match votes.iter_mut().find(|(k, _)| *k == found) {
                Some((_, n)) => *n += 1,
                None => votes.push((found, 1)),
            }
        }
    }
    let mut best: Option<&((String, String), usize)> = None;
    for v in &votes {
        if best.is_none_or(|b| v.1 > b.1) {
            best = Some(v);
        }
    }
    Ok(best.map(|((id, key), _)| model_slot(m, id, key, false)))
}

/// 取樣參數分散在別的節點的（SamplerCustom／SamplerCustomAdvanced 接的 BasicScheduler、KSamplerSelect、CFGGuider）：
/// 「用生成頁的步數、CFG…」要改的就是它們。已經算在取樣節點（有步數和 CFG）裡的不重複算
pub(super) fn chain_slots(m: &Nodes, ids: &[String], samplers: &[SamplerSlot]) -> Vec<SamplerSlot> {
    let mut hit: Vec<String> = vec![];
    for id in ids {
        for k in ["sigmas", "sampler", "guider"] {
            if let Some(from) = input(m, id, k).filter(|v| is_link(v)).and_then(|l| l[0].as_str()) {
                if !hit.iter().any(|h| h == from) {
                    hit.push(from.to_string());
                }
            }
        }
        if class(m.get(id)) == "SamplerCustom" && is_num(m, id, "cfg") && !hit.contains(id) {
            hit.push(id.clone());
        }
    }
    hit.into_iter()
        .filter(|id| m.contains_key(id) && !samplers.iter().any(|s| s.node == *id))
        .map(|id| SamplerSlot {
            marked: false,
            steps: is_num(m, &id, "steps"),
            cfg: is_num(m, &id, "cfg"),
            sampler_name: txt(m, &id, "sampler_name").is_some(),
            scheduler: txt(m, &id, "scheduler").is_some(),
            denoise: is_num(m, &id, "denoise"),
            node: id,
        })
        .filter(|s| !s.field_names().iter().all(|f| *f == "denoise"))
        .collect()
}

/// 圖生圖、局部重繪的重繪幅度要改哪裡：從輸入圖往下游走（輸入圖→VAE Encode→latent→取樣），
/// 取「最前面」的取樣節點（它上游沒有別的取樣節點）。hires 第二段、FaceDetailer 在它後面，不算。
/// 取樣節點自己沒有 denoise（SamplerCustomAdvanced）就看它的 sigmas 接的 BasicScheduler。判斷不出來回傳空（建圖時退回改全部）
pub(super) fn denoise_path(m: &Nodes, ids: &[String], image: &str) -> Vec<String> {
    let mut next: HashMap<String, Vec<String>> = HashMap::new();
    for id in ids {
        for from in m[id]["inputs"].as_object().into_iter().flatten().filter(|(_, v)| is_link(v)).filter_map(|(_, v)| v[0].as_str()) {
            next.entry(from.to_string()).or_default().push(id.clone());
        }
    }
    let mut reach: HashSet<String> = HashSet::new();
    let mut todo = vec![image.to_string()];
    while let Some(x) = todo.pop() {
        for y in next.get(&x).into_iter().flatten() {
            if reach.insert(y.clone()) {
                todo.push(y.clone());
            }
        }
    }
    let samplers: Vec<&String> = ids.iter().filter(|id| reach.contains(*id) && is_sampler_node(m, id)).collect();
    let mut out: Vec<String> = vec![];
    for s in &samplers {
        let up = ancestors(m, s);
        if samplers.iter().any(|o| o != s && up.contains(*o)) {
            continue;
        }
        let own = is_num(m, s, "denoise").then(|| s.to_string());
        let via = input(m, s, "sigmas").filter(|v| is_link(v)).and_then(|l| l[0].as_str()).filter(|n| is_num(m, n, "denoise")).map(str::to_string);
        if let Some(t) = own.or(via).filter(|t| !out.contains(t)) {
            out.push(t);
        }
    }
    out
}

/// 找到受管的 SnapRef 節點，並確認有從第一格開始連續的檔名欄位。
pub(super) fn analyze_snapref(graph: &Value, m: &Nodes, ids: &[String]) -> R<Option<SnapRefSlots>> {
    let marked: Vec<_> = ids.iter().filter(|id| title(m.get(*id)).contains(SNAPREF)).collect();
    let has_ref_marks = ids.iter().any(|id| !ref_marks(title(m.get(id))).is_empty());
    for id in &marked {
        if !matches!(class(m.get(*id)), SNAPREF_CLASS | "SnapRefMoss") {
            return Err(format!("節點 #{}「{}」標了 {SNAPREF}，這個標記只能用在 SnapRefSimple 或 SnapRefMoss", id, label(m.get(*id))));
        }
    }
    let id = match marked.as_slice() {
        [id] if has_ref_marks => return Err(format!("節點 #{id} 的 {SNAPREF} 與 {{{{refN}}}} 標記爭用參考圖編號，請只保留一種標記")),
        [id] => *id,
        [] if !has_ref_marks && mode_mark(graph) == Some("multiref") && family_mark(graph).as_deref() == Some("anima") => {
            let mut snaprefs = ids.iter().filter(|id| class(m.get(*id)) == SNAPREF_CLASS);
            match (snaprefs.next(), snaprefs.next()) {
                (Some(id), None) => id,
                _ => return Ok(None),
            }
        }
        [] => return Ok(None),
        _ => return Err(format!("有多個節點標了 {SNAPREF}（#{}），只能標一顆 SnapRefSimple", marked.iter().map(|id| id.as_str()).collect::<Vec<_>>().join("、#"))),
    };

    let moss = class(m.get(id)) == "SnapRefMoss";
    let mut slots = vec![];
    for n in 1..=SNAPREF_MAX_SLOTS {
        let suffix = if n == 1 && !moss { String::new() } else { format!("_{n}") };
        let reference = format!("reference{suffix}");
        let strength = if moss { format!("weight_{n}") } else { format!("strength{suffix}") };
        let check = |key: &str, valid: fn(&Value) -> bool, kind: &str| -> R<()> {
            if let Some(v) = input(m, id, key) {
                if is_link(v) {
                    return Err(format!("SnapRefSimple 節點 #{id} 的欄位 {key} 接了連線，請改成直接填值"));
                }
                if !valid(v) {
                    return Err(format!("SnapRefSimple 節點 #{id} 的欄位 {key} 必須是{kind}"));
                }
            }
            Ok(())
        };
        check(&reference, Value::is_string, "檔名字串")?;
        check(&strength, Value::is_number, "數字")?;
        if input(m, id, &reference).is_none() {
            if n == 1 {
                return Err(format!("SnapRefSimple 節點 #{id} 缺少欄位 {reference}"));
            }
            continue;
        }
        if n != slots.len() + 1 {
            return Err(format!(
                "SnapRefSimple 節點 #{id} 有 {reference}，但缺少 reference_{}，參考圖欄位必須連續",
                slots.len() + 1
            ));
        }
        slots.push(SnapRefSlot { n, reference, strength });
    }
    Ok(Some(SnapRefSlots { node: id.clone(), slots }))
}

/// 看懂工作流的結構（不管模式需要什麼）。prompt_optional＝找不到提示詞的文字框也不算錯（放大模式）；
/// mode 只用來決定要不要提醒「寬高改不到」（只有文生圖用得到寬高）
pub(super) fn analyze_raw(graph: &Value, mode: &str, prompt_optional: bool) -> R<Analysis> {
    let m = nodes(graph)?;
    let ids = sorted_ids(m);
    let mut a = Analysis { snapref: analyze_snapref(graph, m, &ids)?, ..Analysis::default() };
    // 輸出：沒接圖的閒置輸出忽略，至少要有一個接了圖的
    let mut tiers: [Vec<String>; 3] = Default::default();
    let mut idle: Vec<&String> = vec![];
    for id in &ids {
        let Some(t) = output_tier(m, id) else { continue };
        if input(m, id, "images").is_some_and(is_link) {
            tiers[t].push(id.clone());
        } else {
            idle.push(id);
        }
    }
    a.outputs = tiers.into_iter().find(|t| !t.is_empty()).unwrap_or_default();
    if a.outputs.is_empty() {
        return Err(match idle.first() {
            Some(id) => format!("存圖的節點「{}」沒有接上圖片：把它接到最後出圖的那條線上，再匯出（API）一次", label(m.get(id.as_str()))),
            None => "找不到存圖的節點：工作流的最後要有 Save Image（Preview Image、WAS 的 Image Save 這類存圖或預覽節點也行）".into(),
        });
    }
    let main = main_samplers(m, &ids, &a.outputs);
    match find_prompt_slots(m, &ids, &main, prompt_optional) {
        Ok((slots, placeholder, warns)) => {
            (a.prompt, a.placeholder) = (slots, placeholder);
            a.warnings.extend(warns);
        }
        Err(_) if prompt_optional => {}
        Err(e) => return Err(e),
    }
    (a.negative, a.negative_placeholder) = find_negative(m, &ids, &a.prompt, &main);

    // 輸入圖、遮罩、參考圖：看 Load Image 的標題
    let loaders: Vec<&String> = ids.iter().filter(|id| IMAGE_LOADERS.contains(&class(m.get(id.as_str())))).collect();
    a.load_images = loaders.len();
    let tagged = |tag: &str| -> Vec<String> {
        loaders.iter().filter(|id| title(m.get(id.as_str())).contains(tag)).map(|id| id.to_string()).collect()
    };
    a.image = one(tagged(IMAGE), IMAGE)?;
    a.mask = one(tagged(MASK), MASK)?;
    for id in &loaders {
        for n in ref_marks(title(m.get(id.as_str()))) {
            if a.refs.iter().any(|(k, _)| *k == n) {
                return Err(format!("有好幾個標題寫了 {{{{ref{n}}}}} 的 Load Image：每個編號只能標一個"));
            }
            a.refs.push((n, id.to_string()));
        }
    }
    a.refs.sort();
    let plain: Vec<&&String> = loaders
        .iter()
        .filter(|id| {
            let t = title(m.get(id.as_str()));
            class(m.get(id.as_str())) == "LoadImage" && !t.contains(IMAGE) && !t.contains(MASK) && ref_marks(t).is_empty()
        })
        .collect();
    a.unmarked = plain.len();
    if a.image.is_none() && plain.len() == 1 {
        a.image = Some(plain[0].to_string());
    }
    if let Some(img) = a.image.as_deref().filter(|id| class(m.get(*id)) == "LoadImage") {
        a.image_mask_used = m.values().any(|n| {
            n["inputs"]
                .as_object()
                .is_some_and(|i| i.values().any(|v| is_link(v) && v[0].as_str() == Some(img) && v[1].as_i64() == Some(1)))
        });
    }

    let mut stuck: Vec<String> = vec![]; // 種子接在改不到的節點上
    let mut stuck_size: Vec<String> = vec![];
    for id in &ids {
        for k in ["seed", "noise_seed"] {
            match input(m, id, k) {
                Some(v) if v.is_number() => a.seeds.push((id.clone(), k.to_string())),
                // 種子接在 Primitive／Int 這類節點上：改那個節點的數字
                Some(v) if is_link(v) => match num_source(m, v) {
                    Some(src) if !a.seeds.contains(&src) => a.seeds.push(src),
                    Some(_) => {}
                    None => {
                        if let Some(from) = v[0].as_str().filter(|f| m.contains_key(*f)) {
                            stuck.push(format!("「{}」（#{from}）", label(m.get(from))));
                        }
                    }
                },
                _ => {}
            }
        }
        // 寬高：width、height、batch_size 都是數字，或接在 Primitive 這類節點上（找得到放數字的欄位）
        let field = |k: &str| -> Option<Option<(String, String)>> {
            let v = input(m, id, k)?;
            if v.is_number() {
                Some(Some((id.clone(), k.to_string())))
            } else if is_link(v) {
                Some(num_source(m, v))
            } else {
                None
            }
        };
        if let (Some(w), Some(h), Some(b)) = (field("width"), field("height"), field("batch_size")) {
            if let (Some(w), Some(h)) = (w, h) {
                a.sizes.push(id.clone());
                // batch_size 是找不到數字欄位的連線：建圖時直接把它改成 1
                for (k, src) in [("width", Some(w)), ("height", Some(h)), ("batch_size", b)] {
                    if let Some(src) = src.filter(|s| *s != (id.clone(), k.to_string())) {
                        a.redirects.insert((id.clone(), k.to_string()), src);
                    }
                }
            } else if mode == "txt2img" {
                for k in ["width", "height"] {
                    if let Some(from) = input(m, id, k).filter(|v| is_link(v)).and_then(|v| v[0].as_str()).filter(|f| m.contains_key(*f)) {
                        stuck_size.push(format!("「{}」（#{from}）", label(m.get(from))));
                    }
                }
            }
        }
        if is_num(m, id, "denoise") {
            a.denoise_nodes.push(id.clone());
        }
        if class(m.get(id)).to_lowercase().contains("lora") {
            a.loras.push(id.clone());
        }
        let marked = title(m.get(id)).contains(SAMPLER);
        let slot = SamplerSlot {
            node: id.clone(),
            marked,
            steps: is_num(m, id, "steps"),
            cfg: is_num(m, id, "cfg"),
            sampler_name: txt(m, id, "sampler_name").is_some(),
            scheduler: txt(m, id, "scheduler").is_some(),
            denoise: is_num(m, id, "denoise"),
        };
        if marked {
            if slot.field_names().is_empty() {
                return Err(format!(
                    "標了 {SAMPLER} 的節點「{}」沒有步數、CFG、取樣器、排程、重繪幅度這些欄位可以套",
                    label(m.get(id))
                ));
            }
            a.samplers.push(slot);
        } else if slot.steps && slot.cfg {
            a.samplers.push(slot);
        }
    }
    a.model = find_model(m, &ids)?;
    a.chain = chain_slots(m, &ids, &a.samplers);
    if let Some(img) = a.image.as_deref() {
        a.denoise_path = denoise_path(m, &ids, img);
    }

    stuck.sort();
    stuck.dedup();
    if !stuck.is_empty() {
        a.warnings.push(format!("種子接在 {} 節點，生圖站改不到，每次會出同一張：改接 Primitive Int 或 Seed 節點，或直接把種子填在取樣節點上，再匯出（API）一次", stuck.join("、")));
    }
    stuck_size.sort();
    stuck_size.dedup();
    if !stuck_size.is_empty() {
        a.warnings.push(format!("寬高接在 {} 節點，生圖站改不到，文生圖會照工作流原本的尺寸：改接 Primitive Int 節點，或直接把寬高填在 Empty Latent 節點上，再匯出（API）一次", stuck_size.join("、")));
    }
    if let Some(s) = a.model.as_ref().filter(|s| !s.clip && s.key == "ckpt_name") {
        a.warnings.push(format!(
            "主模型的載入節點「{}」不是標準的 Load Checkpoint，生成頁選的 LoRA 只接在模型上（文字編碼那邊不會套到 LoRA），效果可能比在 ComfyUI 裡弱",
            label(m.get(s.node.as_str()))
        ));
    }
    Ok(a)
}

/// 每個模式需要什麼：沒有就說清楚怎麼標
pub(super) fn validate(a: &Analysis, mode: &str) -> R<()> {
    let need_image = |what: &str| -> R<()> {
        if a.image.is_some() {
            return Ok(());
        }
        Err(match (a.load_images, a.unmarked) {
            (0, _) => format!("{what}需要一張輸入圖：在 ComfyUI 的工作流裡加一個 Load Image（載入圖像）接到要處理的地方，再匯出（API）一次"),
            (_, 0) => format!("{what}需要一張輸入圖：把放輸入圖的 Load Image 節點標題改成 {IMAGE}（現在的 Load Image 都標成別的用途了），再匯出（API）一次"),
            _ => format!("有好幾個 Load Image，不知道哪個是輸入圖：把放輸入圖的那個節點標題改成 {IMAGE}，再匯出（API）一次"),
        })
    };
    match mode {
        "img2img" | "upscale" => need_image(mode_name(mode))?,
        "inpaint" => {
            need_image("局部重繪")?;
            if a.mask.is_none() && !a.image_mask_used {
                return Err(format!(
                    "局部重繪需要遮罩：把放遮罩的 Load Image（或 Load Image (as Mask)）節點標題改成 {MASK}；\
                     或把輸入圖那個 Load Image 的 MASK 輸出接去用（例如接 Set Latent Noise Mask），再匯出（API）一次"
                ));
            }
        }
        "multiref" if a.snapref.is_none() && !a.refs.iter().any(|(n, _)| *n == 1) => {
            return Err("多圖參考需要參考圖：在第一張參考圖的 Load Image 節點標題加上 {{ref1}}（第二張 {{ref2}}，以此類推），或在 SnapRefSimple 的標題加上 {{snapref}}，再匯出一次".into());
        }
        _ => {}
    }
    Ok(())
}

/// 看懂某個模式的工作流：哪裡放提示詞、輸入圖、遮罩、種子、寬高、模型、取樣參數。看不懂就回傳原因（給使用者看的）
pub fn analyze(graph: &Value, mode: &str) -> R<Analysis> {
    if !MODES.contains(&mode) {
        return Err(format!("工作流組只支援這幾種模式：{}", MODES.map(mode_name).join("、")));
    }
    let a = analyze_raw(graph, mode, mode == "upscale")?;
    validate(&a, mode)?;
    Ok(a)
}

impl Analysis {
    /// 「用生成頁的步數、CFG、取樣器…」有沒有地方可以套：取樣節點（KSampler 類），或 SamplerCustom 系接的 Scheduler、KSamplerSelect、CFGGuider
    pub fn page_sampler_ok(&self) -> bool {
        !self.samplers.is_empty() || !self.chain.is_empty()
    }

    /// 要套生成頁取樣參數／重繪幅度的節點：有人標了 {{sampler}} 就只算標的，沒有就全部
    pub fn active_samplers(&self) -> Vec<&SamplerSlot> {
        let marked: Vec<&SamplerSlot> = self.samplers.iter().filter(|s| s.marked).collect();
        if marked.is_empty() {
            self.samplers.iter().collect()
        } else {
            marked
        }
    }

    /// 給設定頁／生成頁看的摘要
    pub fn summary(&self, graph: &Value) -> Value {
        let m = graph.as_object();
        let node = |id: &str| {
            let n = m.and_then(|m| m.get(id));
            json!({"node": id, "class": class(n), "title": label(n)})
        };
        let model = self.model.as_ref().map(|s| {
            let n = m.and_then(|m| m.get(&s.node));
            json!({"node": s.node, "class": class(n), "title": label(n), "key": s.key, "clip": s.clip, "marked": s.marked,
                   "value": n.map(|n| n["inputs"][&s.key].clone())})
        });
        let refs: Vec<Value> = if let Some(s) = &self.snapref {
            s.slots.iter().map(|slot| {
                let mut v = node(&s.node);
                v["n"] = json!(slot.n);
                v["reference"] = json!(slot.reference);
                v["strength"] = json!(slot.strength);
                v
            }).collect()
        } else {
            self.refs.iter().map(|(n, id)| {
                let mut v = node(id);
                v["n"] = json!(n);
                v
            }).collect()
        };
        json!({
            "prompt": self.prompt.iter().map(|(id, _)| node(id)).collect::<Vec<_>>(),
            "placeholder": self.placeholder,
            "negative": self.negative.iter().map(|(id, _)| node(id)).collect::<Vec<_>>(),
            "negative_placeholder": self.negative_placeholder,
            "seeds": self.seeds.len(),
            "sizes": self.sizes.len(),
            "outputs": self.outputs.iter().map(|id| node(id)).collect::<Vec<_>>(),
            "load_images": self.load_images,
            "image": self.image.as_deref().map(node),
            "mask": self.mask.as_deref().map(node),
            "mask_from_image": self.mask.is_none() && self.image_mask_used,
            "refs": refs,
            "model": model,
            "samplers": self.samplers.iter().map(|s| {
                let mut v = node(&s.node);
                v["marked"] = json!(s.marked);
                v["fields"] = json!(s.field_names());
                v
            }).collect::<Vec<_>>(),
            "loras": self.loras.iter().map(|id| node(id)).collect::<Vec<_>>(),
            "warnings": self.warnings,
            "page_sampler_ok": self.page_sampler_ok(),
        })
    }
}
