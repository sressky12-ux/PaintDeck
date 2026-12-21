//! 從節點圖讀回參數（imgmeta）與參數面板欄位清單。

use super::*;
use super::analyze::{analyze_raw, ancestors, find_model, is_sampler_node, main_samplers, num_source, output_tier, sampler_text, trace_loader, txt};

// ---------------------------------------------------------------- 從節點圖讀回參數（imgmeta：ComfyUI 生成的圖）
/// 某個節點自己加上全部上游，近的在前（同一層照輸入欄位的順序）
pub(super) fn upstream(m: &Nodes, start: &str) -> Vec<String> {
    let mut out = vec![start.to_string()];
    let mut i = 0;
    while i < out.len() {
        let id = out[i].clone();
        i += 1;
        let Some(inp) = m.get(&id).and_then(|n| n["inputs"].as_object()) else { continue };
        for from in inp.values().filter(|v| is_link(v)).filter_map(|v| v[0].as_str()) {
            if m.contains_key(from) && !out.iter().any(|o| o == from) {
                out.push(from.to_string());
            }
        }
    }
    out
}

pub(super) fn eval_str_input(m: &Nodes, v: &Value, depth: usize, neg: bool, seen: &mut HashSet<String>) -> Option<String> {
    if let Some(s) = v.as_str() {
        let t = s.trim();
        return (!t.is_empty()).then(|| t.to_string());
    }
    if is_link(v) {
        return eval_text_node(m, v[0].as_str()?, depth + 1, neg, seen);
    }
    None
}

/// 只供讀圖片參數（graph_params）用的唯讀文字求值：支援字串串接（StringConcatenate／CR Combine Prompt／Text Concatenate）、
/// 條件切換（Switch／Boolean）、Wildcard 的 populated_text、ShowText 與多層自訂文字節點
pub(super) fn eval_text_node(m: &Nodes, id: &str, depth: usize, neg: bool, seen: &mut HashSet<String>) -> Option<String> {
    if depth >= 14 || !seen.insert(id.to_string()) {
        return None;
    }
    let node = m.get(id)?;
    let inp = node.get("inputs")?.as_object()?;
    let cls = class(Some(node)).to_lowercase();

    // 1. 優先讀 Dynamic Prompts / Wildcard 已展開的結果
    for k in ["populated_text", "resolved_text", "display_text"] {
        if let Some(s) = inp.get(k).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) {
            return Some(s.to_string());
        }
    }

    // 2. Switch / Select / Boolean 類節點：依開關挑生效分支
    if cls.contains("switch") || cls.contains("select") {
        if let Some(b) = inp.get("boolean").or_else(|| inp.get("switch")).and_then(Value::as_bool) {
            let keys: &[&str] = if b { &["on_true", "text_a", "string_a", "input_1", "a"] } else { &["on_false", "text_b", "string_b", "input_2", "b"] };
            for k in keys {
                if let Some(v) = inp.get(*k) {
                    if let Some(s) = eval_str_input(m, v, depth, neg, seen) {
                        return Some(s);
                    }
                }
            }
        }
        if let Some(idx) = inp.get("select").or_else(|| inp.get("index")).and_then(Value::as_u64) {
            for pat in [format!("input_{idx}"), format!("text_{idx}"), format!("string_{idx}"), format!("input{idx}"), format!("text{idx}"), format!("string{idx}")] {
                if let Some(v) = inp.get(&pat) {
                    if let Some(s) = eval_str_input(m, v, depth, neg, seen) {
                        return Some(s);
                    }
                }
            }
        }
    }

    // 3. 字串串接／組合節點（StringConcatenate、Text Concatenate、CR Combine Prompt、JoinStrings、prefix+text+suffix）
    let concat_groups: &[&[&str]] = &[
        &["string_a", "string_b", "string_c", "string_d"],
        &["text_a", "text_b", "text_c", "text_d"],
        &["text_1", "text_2", "text_3", "text_4"],
        &["text1", "text2", "text3", "text4"],
        &["part1", "part2", "part3", "part4"],
        &["prompt1", "prompt2", "prompt3", "prompt4"],
        &["prefix", "text", "prompt", "string", "suffix"],
    ];
    let looks_concat = cls.contains("concat")
        || cls.contains("combine")
        || cls.contains("join")
        || cls.contains("append")
        || cls.contains("merge")
        || inp.contains_key("string_a")
        || inp.contains_key("text_a")
        || (inp.contains_key("text_1") && inp.contains_key("text_2"))
        || (inp.contains_key("text1") && inp.contains_key("text2"))
        || (inp.contains_key("prefix") && inp.contains_key("suffix"));
    if looks_concat {
        let delim = inp
            .get("delimiter")
            .or_else(|| inp.get("separator"))
            .and_then(Value::as_str)
            .unwrap_or(", ");
        let joiner = if delim.is_empty() { ", " } else { delim };
        for group in concat_groups {
            let mut parts: Vec<String> = vec![];
            for k in *group {
                if let Some(v) = inp.get(*k) {
                    if let Some(s) = eval_str_input(m, v, depth, neg, seen) {
                        parts.push(s);
                    }
                }
            }
            if !parts.is_empty() {
                return Some(parts.join(joiner));
            }
        }
    }

    // 4. 單一文字欄位（直接字串或上游連線）
    let direct_keys: &[&str] = if neg {
        &["negative", "text_negative", "negative_prompt", "text", "prompt", "user_prompt", "value", "string", "String", "prompt_text", "multiline_string", "string_field", "text_0", "input_text", "caption", "instruction"]
    } else {
        &["positive", "text_positive", "positive_prompt", "text", "prompt", "user_prompt", "value", "string", "String", "prompt_text", "multiline_string", "string_field", "text_0", "input_text", "caption", "instruction", "text_g", "text_l", "t5xxl", "clip_l"]
    };
    for k in direct_keys {
        if let Some(v) = inp.get(*k) {
            if let Some(s) = eval_str_input(m, v, depth, neg, seen) {
                return Some(s);
            }
        }
    }

    // 5. 沿 conditioning／ctx／pipe／單一連線中繼繼續往上找
    let next_keys: &[&str] = if neg {
        &["negative", "neg", "conditioning", "cond", "base_ctx", "ctx", "context", "basic_pipe", "pipe", "input", "anything", "*"]
    } else {
        &["positive", "pos", "conditioning", "cond", "base_ctx", "ctx", "context", "basic_pipe", "pipe", "input", "anything", "*"]
    };
    for k in next_keys {
        if let Some(v) = inp.get(*k).filter(|v| is_link(v)) {
            if let Some(s) = eval_text_node(m, v[0].as_str()?, depth + 1, neg, seen) {
                return Some(s);
            }
        }
    }
    for (k, v) in inp {
        if (k.starts_with("conditioning") || k.ends_with("_cond") || k.contains("text")) && is_link(v) {
            if let Some(s) = eval_text_node(m, v[0].as_str()?, depth + 1, neg, seen) {
                return Some(s);
            }
        }
    }
    None
}

pub(super) fn eval_sampler_prompt(m: &Nodes, sampler_id: &str, neg: bool) -> Option<String> {
    let inp = m.get(sampler_id)?.get("inputs")?;
    let via = |obj: &Value, k: &str| obj.get(k).filter(|v| is_link(v)).and_then(|l| l[0].as_str().map(str::to_string));
    let key = if neg { "negative" } else { "positive" };
    let mut seen = HashSet::new();
    if let Some(from) = via(inp, key) {
        if let Some(s) = eval_text_node(m, &from, 0, neg, &mut seen) {
            return Some(s);
        }
    }
    if let Some(guider_id) = via(inp, "guider") {
        if let Some(guider) = m.get(&guider_id).and_then(|n| n.get("inputs")) {
            let keys: &[&str] = if neg { &["negative"] } else { &["positive", "conditioning", "cond"] };
            for k in keys {
                if let Some(from) = via(guider, k) {
                    let mut seen2 = HashSet::new();
                    if let Some(s) = eval_text_node(m, &from, 0, neg, &mut seen2) {
                        return Some(s);
                    }
                }
            }
        }
    }
    None
}

pub(super) fn looks_like_asset_file(s: &str) -> bool {
    let low = s.trim().to_lowercase();
    [".safetensors", ".ckpt", ".pt", ".pth", ".bin", ".gguf", ".png", ".jpg", ".jpeg", ".webp", ".mp4"]
        .iter()
        .any(|ext| low.ends_with(ext))
}

/// 最後保底：沿主要取樣器上游找名字像文字編碼器／提示詞框的自訂節點（避開負面、模型載入、存檔節點）
pub(super) fn fallback_upstream_prompt(m: &Nodes, up: &[String]) -> Option<String> {
    for id in up {
        let Some(node) = m.get(id) else { continue };
        let cls = class(Some(node)).to_lowercase();
        let ttl = title(Some(node)).to_lowercase();
        if cls.contains("loader") || cls.contains("save") || cls.contains("lora") || cls.contains("sampler") || cls.contains("latent") {
            continue;
        }
        if cls.contains("negative") || ttl.contains("negative") || ttl.contains("負面") || ttl.contains("负面") {
            continue;
        }
        let looks_prompt = cls.contains("encode")
            || cls.contains("prompt")
            || cls.contains("text")
            || cls.contains("string")
            || cls.contains("wildcard");
        if !looks_prompt {
            continue;
        }
        let mut seen = HashSet::new();
        if let Some(s) = eval_text_node(m, id, 0, false, &mut seen) {
            if !looks_like_asset_file(&s) {
                return Some(s);
            }
        }
    }
    None
}

/// ComfyUI 存在圖裡的節點圖（API 格式）→ 生成頁的參數：提示詞、負面、種子、步數、CFG、取樣器、排程、尺寸、主模型、LoRA。
/// 跟匯入工作流同一套找法：從「最前面的主要取樣器」往上游找（hires 第二段、refiner 在它後面，不算），
/// 所以 SamplerCustomAdvanced＋CFGGuider＋BasicScheduler、Qwen／Flux／MOSS 的文字編碼節點、Primitive／串接文字都讀得到。
/// 找不到取樣節點是 None；找不到提示詞時 prompt 是空字串。size＝圖本身的尺寸（工作流裡找不到 Empty Latent 時用）
pub fn graph_params(graph: &Value, size: (u32, u32)) -> Option<Value> {
    let m = nodes(graph).ok()?;
    let ids = sorted_ids(m);
    let mut tiers: [Vec<String>; 3] = Default::default();
    for id in &ids {
        if let Some(t) = output_tier(m, id).filter(|_| input(m, id, "images").is_some_and(is_link)) {
            tiers[t].push(id.clone());
        }
    }
    let outputs = tiers.into_iter().find(|t| !t.is_empty()).unwrap_or_default();
    let mut samplers = main_samplers(m, &ids, &outputs);
    if samplers.is_empty() {
        samplers = ids.iter().filter(|id| is_sampler_node(m, id)).cloned().collect();
    }
    let first = samplers
        .iter()
        .find(|s| {
            let up = ancestors(m, s);
            !samplers.iter().any(|o| o != *s && up.contains(o))
        })
        .or(samplers.first())?
        .clone();
    let up = upstream(m, &first);
    // 數字：直接填的，或接在 Primitive／Int 這類節點上的
    let at = |id: &str, k: &str| -> Option<Value> {
        let v = input(m, id, k)?;
        if v.is_number() {
            return Some(v.clone());
        }
        let (n, f) = num_source(m, v)?;
        input(m, &n, &f).cloned()
    };
    let num = |keys: &[&str]| up.iter().find_map(|id| keys.iter().find_map(|k| at(id, k)));
    let word = |k: &str| up.iter().find_map(|id| txt(m, id, k).map(str::to_string));
    let pos = sampler_text(m, &first, false).unwrap_or_default();
    // 負面接的是 ConditioningZeroOut（Qwen、Flux 常見）時會一路走回正面的文字框：那種不算負面
    let neg: Slots = sampler_text(m, &first, true).unwrap_or_default().into_iter().filter(|s| !pos.contains(s)).collect();
    let text = |slots: &Slots| slots.iter().find_map(|(id, k)| txt(m, id, k).filter(|t| !t.trim().is_empty())).unwrap_or("").to_string();
    let pos_text = {
        let t = text(&pos);
        if !t.is_empty() {
            t
        } else {
            eval_sampler_prompt(m, &first, false)
                .or_else(|| fallback_upstream_prompt(m, &up))
                .unwrap_or_default()
        }
    };
    let neg_text = {
        let t = text(&neg);
        if !t.is_empty() {
            t
        } else {
            eval_sampler_prompt(m, &first, true)
                .filter(|s| s != &pos_text)
                .unwrap_or_default()
        }
    };
    let (w, h) = up
        .iter()
        .find_map(|id| {
            input(m, id, "batch_size")?;
            Some((at(id, "width")?.as_u64()?, at(id, "height")?.as_u64()?))
        })
        .unwrap_or((size.0 as u64, size.1 as u64));
    // LoRA：主要取樣器上游的 LoRA 節點（照節點編號排）；rgthree 的 Power Lora Loader 每格是 {"on", "lora", "strength"}
    let in_up: HashSet<&String> = up.iter().collect();
    let mut loras: Vec<Value> = vec![];
    for id in ids.iter().filter(|id| in_up.contains(id)) {
        if let Some(name) = txt(m, id, "lora_name").filter(|n| *n != "None") {
            let s = ["strength_model", "strength", "lora_strength"].iter().find_map(|k| input(m, id, k).and_then(Value::as_f64));
            loras.push(json!({"name": name, "strength": s.unwrap_or(1.0)}));
        }
        for v in m[id]["inputs"].as_object().into_iter().flatten().map(|(_, v)| v) {
            if let Some(name) = v.get("lora").and_then(Value::as_str).filter(|n| *n != "None" && v["on"] != json!(false)) {
                loras.push(json!({"name": name, "strength": v["strength"].as_f64().unwrap_or(1.0)}));
            }
        }
    }
    let turbo = |l: &Value| l["name"].as_str().is_some_and(graphs::is_turbo_lora);
    let mut p = json!({
        "mode": "txt2img", "prompt": pos_text, "negative": neg_text, "width": w, "height": h,
        "loras": loras.iter().filter(|l| !turbo(l)).cloned().collect::<Vec<_>>(),
        "turbo_lora": loras.iter().find(|l| turbo(l)).map(|l| l["name"].clone()).unwrap_or(json!(false)),
    });
    if let Some(v) = num(&["seed", "noise_seed"]).filter(|v| v.is_i64() || v.is_u64()) {
        p["seed"] = v;
    }
    for (k, keys) in [("steps", ["steps"]), ("cfg", ["cfg"])] {
        if let Some(v) = num(&keys) {
            p[k] = v;
        }
    }
    for (k, field) in [("sampler", "sampler_name"), ("scheduler", "scheduler")] {
        if let Some(v) = word(field) {
            p[k] = json!(v);
        }
    }
    let model = trace_loader(m, &first).or_else(|| find_model(m, &ids).ok().flatten().map(|s| (s.node, s.key)));
    if let Some(name) = model.and_then(|(id, k)| txt(m, &id, &k).map(str::to_string)).filter(|n| !n.is_empty()) {
        p["model"] = json!(name);
    }
    Some(p)
}

// ---------------------------------------------------------------- 參數欄位清單（參數面板）
pub(super) fn input_spec<'a>(oi: &'a Value, cls: &str, key: &str) -> Option<&'a Value> {
    let i = oi.get(cls)?.get("input")?;
    ["required", "optional"].iter().find_map(|g| i.get(*g)?.get(key))
}

/// 每個非連線的欄位一筆：節點、欄位、目前值、型別（INT／FLOAT／STRING／BOOLEAN／COMBO）、範圍／選項（讀 ComfyUI 的 /object_info）。
/// group：common＝取樣參數、主模型檔、LoRA；advanced＝其他。auto：生圖站自己會填（提示詞、種子、寬高、輸入圖、存檔前綴），畫面上可以藏起來。
/// missing：下拉選項裡沒有目前的值（別人的模型檔名在這台電腦沒有）；node_missing：這台 ComfyUI 沒有這種節點（缺自訂節點）
pub fn fields(graph: &Value, mode: &str, object_info: &Value) -> Vec<Value> {
    let Ok(m) = nodes(graph) else { return vec![] };
    let a = analyze_raw(graph, mode, true).unwrap_or_default();
    let mut auto: HashSet<(String, String)> = HashSet::new();
    for (id, k) in a.prompt.iter().chain(&a.negative).chain(&a.seeds) {
        auto.insert((id.clone(), k.clone()));
    }
    for id in &a.sizes {
        let real = |k: &str| a.redirects.get(&(id.clone(), k.to_string())).cloned().unwrap_or_else(|| (id.clone(), k.to_string()));
        auto.insert(real("batch_size"));
        if mode == "txt2img" {
            auto.insert(real("width"));
            auto.insert(real("height"));
        }
    }
    for id in &a.outputs {
        auto.insert((id.clone(), "filename_prefix".into()));
    }
    let slots: Vec<&String> = match mode {
        "img2img" | "upscale" => a.image.iter().collect(),
        "inpaint" => a.image.iter().chain(&a.mask).collect(),
        "multiref" => {
            if let Some(snap) = &a.snapref {
                for slot in &snap.slots {
                    auto.insert((snap.node.clone(), slot.reference.clone()));
                    auto.insert((snap.node.clone(), slot.strength.clone()));
                }
            }
            a.refs.iter().map(|(_, id)| id).collect()
        }
        _ => vec![],
    };
    for id in slots {
        auto.insert((id.clone(), "image".into()));
    }
    // 出圖時會換成 SaveImage 的輸出節點（Image Save、Preview Image…）：它們原本的欄位用不到
    let skip: Vec<String> = a.outputs.iter().filter(|id| class(m.get(*id)) != "SaveImage").cloned().collect();
    let common = |id: &str, k: &str| {
        let model_slot = a.model.as_ref().is_some_and(|s| s.node == id && s.key == k);
        let lora = a.loras.iter().any(|l| l == id) && matches!(k, "lora_name" | "strength_model" | "strength_clip");
        SAMPLER_FIELDS.contains(&k) || model_slot || lora
    };
    field_rows(m, &auto, &skip, &common, object_info)
}

/// 參數面板的欄位列（生圖工作流、影片工作流共用）：每個非連線的欄位一筆。
/// auto＝生圖站自己會填的欄位；skip＝整個節點不列；common＝算「常用」的欄位
pub(crate) fn field_rows(
    m: &Nodes,
    auto: &HashSet<(String, String)>,
    skip: &[String],
    common: &dyn Fn(&str, &str) -> bool,
    object_info: &Value,
) -> Vec<Value> {
    let info_known = object_info.as_object().is_some_and(|o| !o.is_empty());
    let mut out = vec![];
    for id in sorted_ids(m) {
        let cls = class(m.get(&id));
        if skip.contains(&id) {
            continue;
        }
        let known = !info_known || object_info.get(cls).is_some();
        for (k, v) in m[&id]["inputs"].as_object().into_iter().flatten() {
            if is_link(v) || v.is_array() || v.is_object() || v.is_null() {
                continue;
            }
            let spec = input_spec(object_info, cls, k);
            let head = spec.and_then(|s| s.get(0));
            let opts = spec.and_then(|s| s.get(1));
            // 型別：舊寫法 [[選項…], {…}]、新寫法 ["COMBO", {options}]、["INT", {min, max}]；ComfyUI 沒有這個節點就看值猜
            let mut options: Option<Vec<Value>> = None;
            let ty = match head {
                Some(Value::Array(list)) => {
                    options = Some(list.clone());
                    "COMBO"
                }
                Some(Value::String(t)) if t == "COMBO" => {
                    options = Some(opts.and_then(|o| o.get("options")).and_then(Value::as_array).cloned().unwrap_or_default());
                    "COMBO"
                }
                Some(Value::String(t)) if matches!(t.as_str(), "INT" | "FLOAT" | "STRING" | "BOOLEAN") => match t.as_str() {
                    "INT" => "INT",
                    "FLOAT" => "FLOAT",
                    "STRING" => "STRING",
                    _ => "BOOLEAN",
                },
                _ => match v {
                    Value::Bool(_) => "BOOLEAN",
                    Value::Number(n) if n.is_i64() || n.is_u64() => "INT",
                    Value::Number(_) => "FLOAT",
                    _ => "STRING",
                },
            };
            let is_auto = auto.contains(&(id.clone(), k.clone()));
            let common = !is_auto && common(&id, k);
            let mut f = json!({
                "key": format!("{id}.{k}"), "node": id, "class": cls, "title": label(m.get(&id)), "input": k,
                "value": v, "type": ty, "group": if common { "common" } else { "advanced" }, "auto": is_auto,
                "missing": false, "node_missing": !known,
            });
            if let Some(list) = &options {
                f["options"] = json!(list);
                f["missing"] = json!(!list.is_empty() && v.is_string() && !list.contains(v));
            }
            if let Some(o) = opts.and_then(Value::as_object) {
                for key in ["min", "max", "step", "default", "multiline"] {
                    if let Some(x) = o.get(key) {
                        f[key] = x.clone();
                    }
                }
            }
            out.push(f);
        }
    }
    out
}
