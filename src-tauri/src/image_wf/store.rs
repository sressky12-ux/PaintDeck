//! 取代內建功能設定與 data/image_workflows 存檔管理。

use super::*;
use super::analyze::txt;

// ---------------------------------------------------------------- 取代內建功能（settings 的 feature_flows）
/// feature_flows 的鍵：「<家族>.<模式>」，例如 anima.inpaint
pub fn flow_key_ok(key: &str) -> bool {
    match key.split_once('.') {
        Some((fam, mode)) => !fam.is_empty() && fam.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') && MODES.contains(&mode),
        None => false,
    }
}

/// 這個家族的這個模式有沒有被指定取代：回傳工作流組代號。builtin＝請求硬要用內建的
pub fn pick_flow<'a>(flows: &'a Value, fam: &str, mode: &str, builtin: bool) -> Option<&'a str> {
    if builtin || !MODES.contains(&mode) {
        return None;
    }
    flows.get(format!("{fam}.{mode}")).and_then(Value::as_str).filter(|s| !s.is_empty())
}

// ---------------------------------------------------------------- 存檔：data\image_workflows\<代號>.json
pub fn dir(data: &Path) -> PathBuf {
    data.join("image_workflows")
}

pub(super) fn path_of(dir: &Path, id: &str) -> R<PathBuf> {
    if id.is_empty() || crate::video_wf::id_of(id) != id {
        return Err("生圖工作流的代號不對".into());
    }
    Ok(dir.join(format!("{id}.json")))
}

/// 舊格式 {"name", "added", "graph"} → 新格式（只在記憶體裡轉）；補齊 options、family、source
pub fn normalize(mut wf: Value) -> Value {
    let Some(o) = wf.as_object_mut() else { return json!({"name": "", "graphs": {}, "options": {"page_sampler": false}, "family": "", "source": "import"}) };
    if !o.get("graphs").is_some_and(Value::is_object) {
        let mut graphs = Map::new();
        if let Some(g) = o.remove("graph") {
            graphs.insert("txt2img".into(), g);
        }
        o.insert("graphs".into(), Value::Object(graphs));
    }
    o.remove("graph");
    if !o.get("options").is_some_and(Value::is_object) {
        o.insert("options".into(), json!({}));
    }
    if !o["options"].get("page_sampler").is_some_and(Value::is_boolean) {
        o["options"]["page_sampler"] = json!(false);
    }
    if !o.get("family").is_some_and(Value::is_string) {
        o.insert("family".into(), json!(""));
    }
    if !matches!(o.get("source").and_then(Value::as_str), Some("import" | "builtin")) {
        o.insert("source".into(), json!("import"));
    }
    wf
}

/// 是不是生圖站自己匯出的工作流組檔（{"name", "graphs": {"<模式>": 節點圖}}），不是 ComfyUI 的工作流
pub fn is_set_file(v: &Value) -> bool {
    v.get("graphs").and_then(Value::as_object).is_some_and(|g| !g.is_empty() && g.keys().all(|k| MODES.contains(&k.as_str())))
}

pub fn load(dir: &Path, id: &str) -> R<Value> {
    let path = path_of(dir, id)?;
    let text = std::fs::read_to_string(&path)
        .map_err(|_| format!("找不到生圖工作流「{id}」：到「設定 → 模型與工作流」重新匯入"))?;
    serde_json::from_str(&text)
        .map(normalize)
        .map_err(|_| format!("生圖工作流「{id}」的檔案壞了：到「設定 → 模型與工作流」重新匯入"))
}

/// 這個工作流組有哪些模式的圖（照 MODES 的順序，不管看不看得懂）
pub fn modes_of(wf: &Value) -> Vec<&'static str> {
    MODES.into_iter().filter(|m| wf["graphs"].get(*m).is_some_and(Value::is_object)).collect()
}

pub fn has_mode(wf: &Value, mode: &str) -> bool {
    wf["graphs"].get(mode).is_some_and(Value::is_object)
}

/// 工作流組的多圖參考模式能否用受管的 SnapRef 槽位接收生成頁的參考圖。
pub fn has_multiref_snapref(wf: &Value) -> bool {
    analyze(&wf["graphs"]["multiref"], "multiref").is_ok_and(|a| a.snapref.is_some())
}

/// 某個模式的圖用的主模型檔名（看不懂這張圖、找不到主模型載入節點就是 None）
pub fn graph_model_file(graph: &Value, mode: &str) -> Option<String> {
    let slot = analyze(graph, mode).ok()?.model?;
    txt(nodes(graph).ok()?, &slot.node, &slot.key).map(str::to_string)
}

/// 工作流組的主模型檔名：依序找每個模式的圖，第一個看得懂、找得到主模型載入節點的
pub fn model_file(wf: &Value) -> Option<String> {
    modes_of(wf).into_iter().find_map(|mode| graph_model_file(&wf["graphs"][mode], mode))
}

pub(super) fn entry(id: &str, wf: &Value) -> Value {
    let wf = normalize(wf.clone());
    let (mut modes, mut summary, mut errors) = (vec![], Map::new(), Map::new());
    for mode in modes_of(&wf) {
        let g = &wf["graphs"][mode];
        match analyze(g, mode) {
            Ok(a) => {
                modes.push(mode);
                summary.insert(mode.to_string(), a.summary(g));
            }
            Err(e) => {
                errors.insert(mode.to_string(), json!(e));
            }
        }
    }
    let mut e = json!({
        "id": id, "name": wf["name"], "added": wf["added"], "family": wf["family"], "source": wf["source"],
        "options": wf["options"], "modes": modes, "model_file": model_file(&wf),
    });
    // 舊版網頁讀的 info／error：第一個看得懂的模式的摘要
    match modes.first() {
        Some(first) => e["info"] = summary[*first].clone(),
        None => {
            e["error"] = json!(errors.values().next().and_then(Value::as_str).unwrap_or("這個工作流組裡沒有任何工作流"));
        }
    }
    // 有任何一個模式可以套就算可以（一個都看不懂時不灰掉）
    e["page_sampler_ok"] = json!(summary.is_empty() || summary.values().any(|s| s["page_sampler_ok"] == json!(true)));
    e["summary"] = Value::Object(summary);
    e["errors"] = Value::Object(errors);
    e
}

pub fn list(dir: &Path) -> Vec<Value> {
    let mut out: Vec<Value> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let path = e.path();
            let id = path.file_stem()?.to_str()?.to_string();
            if path.extension()?.to_str()? != "json" || crate::video_wf::id_of(&id) != id {
                return None;
            }
            let wf: Value = serde_json::from_str(&std::fs::read_to_string(&path).ok()?).ok()?;
            Some(entry(&id, &wf))
        })
        .collect();
    out.sort_by(|a, b| a["name"].as_str().cmp(&b["name"].as_str()));
    out
}

pub(super) fn write_set(dir: &Path, id: &str, wf: &Value) -> R<()> {
    std::fs::create_dir_all(dir).map_err(|e| format!("建立資料夾失敗：{e}"))?;
    let text = serde_json::to_string_pretty(wf).map_err(|e| e.to_string())?;
    let path = path_of(dir, id)?;
    // 先寫暫存檔再換名，寫到一半當機也不會弄壞原本的
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, text)
        .and_then(|_| std::fs::rename(&tmp, &path))
        .map_err(|e| format!("存檔失敗：{e}"))
}

/// 存工作流組時一起寫的資料
#[derive(Debug, Default, Clone)]
pub struct Meta {
    /// 模型家族（sdxl、flux…）；None＝不動
    pub family: Option<String>,
    /// "import"｜"builtin"；None＝新組用 import、舊組不動
    pub source: Option<String>,
}

/// 把某個模式的圖存進工作流組：看得懂才存。set_id＝存進這個既有的組；沒給就用名字（同名的組已經存在就加進去／換掉那個模式，其他模式保留）
pub fn save(dir: &Path, name: &str, set_id: Option<&str>, mode: &str, graph: &Value, meta: &Meta) -> R<Value> {
    analyze(graph, mode)?;
    let name: String = name.trim().chars().take(60).collect();
    let id = match set_id {
        Some(id) => id.to_string(),
        None if name.is_empty() => return Err("幫這個工作流取個名字".into()),
        None => crate::video_wf::id_of(&name),
    };
    let path = path_of(dir, &id)?;
    let old = match std::fs::read_to_string(&path) {
        Ok(t) => match serde_json::from_str::<Value>(&t) {
            Ok(v) => Some(normalize(v)),
            Err(_) if set_id.is_some() => return Err(format!("生圖工作流「{id}」的檔案壞了：刪掉再重新匯入")),
            Err(_) => None,
        },
        Err(_) if set_id.is_some() => return Err(format!("找不到生圖工作流「{id}」")),
        Err(_) => None,
    };
    let mut wf = old.unwrap_or_else(|| normalize(json!({"name": name, "added": now()})));
    if set_id.is_none() && !name.is_empty() {
        wf["name"] = json!(name);
    }
    wf["graphs"][mode] = graph.clone();
    if let Some(f) = &meta.family {
        wf["family"] = json!(f);
    }
    if let Some(s) = meta.source.as_deref().filter(|s| matches!(*s, "import" | "builtin")) {
        wf["source"] = json!(s);
    }
    write_set(dir, &id, &wf)?;
    Ok(entry(&id, &wf))
}

/// 「用生成頁的步數、CFG…」開關
pub fn set_options(dir: &Path, id: &str, page_sampler: bool) -> R<Value> {
    set_options_all(dir, id, Some(page_sampler), None)
}

/// 工作流組的選項：page_sampler（用生成頁的步數、CFG…）、prompt_mode（replace＝整格換掉，append＝保留原本的文字、生成頁的接在後面）；None＝不動
pub fn set_options_all(dir: &Path, id: &str, page_sampler: Option<bool>, prompt_mode: Option<&str>) -> R<Value> {
    if let Some(m) = prompt_mode.filter(|m| !matches!(*m, "replace" | "append")) {
        return Err(format!("提示詞模式只能是 replace 或 append（送來的是 {m}）"));
    }
    let mut wf = load(dir, id)?;
    if let Some(on) = page_sampler {
        wf["options"]["page_sampler"] = json!(on);
    }
    if let Some(m) = prompt_mode {
        wf["options"]["prompt_mode"] = json!(m);
    }
    write_set(dir, id, &wf)?;
    Ok(entry(id, &wf))
}

/// 刪某個模式（最後一個模式刪掉就整組刪掉）；mode＝None 整組刪掉。回傳整組是不是都刪了
pub fn remove(dir: &Path, id: &str, mode: Option<&str>) -> R<bool> {
    let path = path_of(dir, id)?;
    if !path.is_file() {
        return Err(format!("找不到生圖工作流「{id}」"));
    }
    if let Some(mode) = mode {
        let mut wf = load(dir, id)?;
        if !has_mode(&wf, mode) {
            return Err(format!("工作流「{id}」沒有{}的工作流", mode_name(mode)));
        }
        if let Some(g) = wf["graphs"].as_object_mut() {
            g.remove(mode);
        }
        if !modes_of(&wf).is_empty() {
            write_set(dir, id, &wf)?;
            return Ok(false);
        }
    }
    std::fs::remove_file(&path).map_err(|e| format!("刪除失敗：{e}"))?;
    Ok(true)
}
