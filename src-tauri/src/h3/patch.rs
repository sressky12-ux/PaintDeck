//! 節點覆寫：節點圖組好之後，照請求的 overrides 改輸入值、照 disable 略過節點。
//! 只改值不改線：連線由組圖程式負責，使用者填的東西不能把圖接到別的地方去，也不能讓 ComfyUI 讀寫 input／output 以外的路徑。
use serde_json::{json, Map, Value};
use std::collections::HashMap;

/// 節點編號 → 中文名稱。同一類節點有好幾顆時，用它指定要改哪一顆
pub type Titles = HashMap<String, String>;

/// 略過以後，第一個輸出直接改接這個輸入（同型別）。不在表上的節點拿掉會斷線，一律回錯誤
const BYPASS: &[(&str, &str)] = &[
    ("LoraLoaderModelOnly", "model"),
    ("ModelAttentionBackend", "model"),
    ("BlockSparseAttention", "model"),
    ("MiniMaxH3SigmaShift", "model"),
    ("MiniMaxChunkFeedForward", "model"),
    ("MiniMaxH3FunControlNetApply", "model"),
    ("MiniMaxH3AddGuide", "positive"),
    ("AnimaH3AddRefLatents", "positive"),
    ("MiniMaxH3RefModApply", "conditioning"),
    ("ImageFromBatch", "image"),
    ("TrimAudioDuration", "audio"),
    ("Canny", "image"),
];
/// 沒有下游、拿掉不影響成品的輸出節點
const DROPPABLE: &[&str] = &["SaveImage", "PreviewAny"];
const OUTPUTS: &[&str] = &["SaveImage", "PreviewAny", "SaveVideo", "SaveConditioning", "H3ContinuousSaveLatent"];
/// 兩段式、長片接續靠這些檔名找上一步的結果，改了就接不回來
const MANAGED: &[(&str, &str)] = &[
    ("SaveConditioning", "filename_prefix"),
    ("ConditioningLoader", "conditioning_name"),
    ("H3ContinuousSaveLatent", "filename_prefix"),
    ("H3ContinuousSaveLatent", "clip_index"),
    ("H3ContinuousLoadLatent", "latent_path"),
    ("H3ContinuousLoadLatent", "clip_index"),
];
/// 素材載入節點的檔名欄位
const MEDIA: &[(&str, &str)] = &[("LoadImage", "image"), ("LoadVideo", "file"), ("LoadAudio", "audio")];
/// 一般文字欄位：內容是給模型看的，不當路徑檢查
const TEXTS: &[&str] = &["prompt", "text"];

/// 指定哪些節點：類別必填，標題選填（不分就是同類全部）
struct Target {
    class: String,
    title: String,
}

#[derive(Default)]
pub struct Patch {
    overrides: Vec<(Target, Map<String, Value>)>,
    disable: Vec<Target>,
}

/// 套用結果：每一條有沒有對到節點。兩段式有兩張圖，兩張都套完才知道有沒有填錯
#[derive(Default)]
pub struct Hits {
    overrides: Vec<bool>,
    disable: Vec<bool>,
    seen: Vec<String>,
}

fn text(v: &Value, k: &str) -> String {
    v[k].as_str().unwrap_or("").trim().to_string()
}

fn target(v: &Value, what: &str) -> Result<Target, String> {
    let (class, title) = match v {
        Value::String(s) => (s.trim().to_string(), String::new()),
        _ => (text(v, "class"), text(v, "title")),
    };
    if class.is_empty() || class.len() > 120 || title.len() > 400 {
        return Err(format!("{what} 每一條都要寫節點類別（class）"));
    }
    Ok(Target { class, title })
}

fn list<'a>(p: &'a Value, k: &str) -> Result<&'a [Value], String> {
    match p.get(k) {
        None | Some(Value::Null) => Ok(&[]),
        Some(Value::Array(a)) if a.len() <= 200 => Ok(a),
        Some(Value::Array(_)) => Err(format!("{k} 一次最多 200 條")),
        Some(_) => Err(format!("{k} 要是陣列")),
    }
}

/// 檔名、選項這類字串：擋絕對路徑、磁碟代號、網址和往上層跳
pub fn safe_value(v: &str) -> bool {
    !v.chars().any(char::is_control) && !v.contains(':') && !v.starts_with(['/', '\\', '~']) && !v.split(['/', '\\']).any(|x| x.trim_matches([' ', '.']).is_empty() && x.contains(".."))
}

/// 輸出檔名前綴：%date:yyyy-MM-dd% 這種代換字串可以留，其他照路徑規則；封面資料夾裡的檔不會進圖庫，不讓成片存過去
fn safe_prefix(v: &str) -> bool {
    let mut plain = String::new();
    for (i, part) in v.split('%').enumerate() {
        if i % 2 == 0 {
            plain.push_str(part);
        } else if part.contains(['/', '\\']) || part.contains("..") {
            return false;
        } else {
            plain.push('x');
        }
    }
    let dirs: Vec<&str> = plain.split(['/', '\\']).collect();
    v.len() <= 200 && safe_value(&plain) && dirs.iter().all(|x| !x.trim().is_empty()) && !dirs.iter().any(|x| x.eq_ignore_ascii_case("_poster"))
}

fn is_link(v: &Value) -> bool {
    v.as_array().is_some_and(|a| a.len() == 2 && a[0].is_string() && a[1].is_i64())
}

/// 沒有另外取名的節點，用它載入的檔名當名稱
fn title_of(id: &str, node: &Value, titles: &Titles) -> String {
    if let Some(t) = titles.get(id) {
        return t.clone();
    }
    ["lora_name", "image", "file", "audio", "unet_name", "clip_name", "ckpt_name", "name"].iter().find_map(|k| node["inputs"][*k].as_str()).unwrap_or("").to_string()
}

/// 給畫面列節點用：編號 → {class, title, can_disable}
pub fn describe(nodes: &Map<String, Value>, titles: &Titles) -> Value {
    let rows = nodes.iter().map(|(id, n)| {
        let class = n["class_type"].as_str().unwrap_or("");
        let can = DROPPABLE.contains(&class) || BYPASS.iter().any(|(c, _)| *c == class) && bypass_block(nodes, id).is_none();
        (id.clone(), json!({"class": class, "title": title_of(id, n, titles), "can_disable": can}))
    });
    Value::Object(rows.collect())
}

/// 封面是從成片抽一格存成 PNG：抽格節點直通的話，整支片會一格一張全存出來
fn bypass_block(nodes: &Map<String, Value>, id: &str) -> Option<String> {
    (nodes[id]["class_type"] == "ImageFromBatch" && users(nodes, id).iter().any(|u| nodes[u]["class_type"] == "SaveImage"))
        .then(|| "ImageFromBatch 是封面的抽格，不要封面請略過同名的 SaveImage".to_string())
}

fn users(nodes: &Map<String, Value>, id: &str) -> Vec<String> {
    nodes.iter().filter(|(_, n)| n["inputs"].as_object().is_some_and(|i| i.values().any(|v| is_link(v) && v[0] == id))).map(|(k, _)| k.clone()).collect()
}

impl Patch {
    pub fn from(p: &Value) -> Result<Patch, String> {
        let mut out = Patch::default();
        for o in list(p, "overrides")? {
            let t = target(o, "overrides")?;
            let inputs = o["inputs"].as_object().filter(|m| !m.is_empty()).ok_or_else(|| format!("overrides 的 {} 沒有寫 inputs（要改的欄位和值）", t.class))?;
            for (k, v) in inputs {
                let name = format!("{}.{k}", t.class);
                if k.is_empty() || k.len() > 80 || !k.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-' | ' ')) {
                    return Err(format!("{name}：欄位名稱不對"));
                }
                if MANAGED.contains(&(t.class.as_str(), k.as_str())) {
                    return Err(format!("{name} 由繪匣管理（兩段式、接續靠它找檔案），不能改"));
                }
                match v {
                    Value::Number(_) | Value::Bool(_) => {}
                    Value::String(s) => {
                        let safe = if TEXTS.contains(&k.as_str()) {
                            s.len() <= 200_000
                        } else if k == "filename_prefix" {
                            safe_prefix(s)
                        } else if MEDIA.contains(&(t.class.as_str(), k.as_str())) {
                            crate::h3chain::file_ok(s)
                        } else {
                            s.len() <= 4000 && safe_value(s)
                        };
                        if !safe {
                            return Err(format!("{name}：「{}」不能用（不收絕對路徑、磁碟代號、上層資料夾；素材只收已匯入的檔名）", s.chars().take(80).collect::<String>()));
                        }
                    }
                    _ => return Err(format!("{name} 只能填文字、數字或開關，不能改連線")),
                }
            }
            out.overrides.push((t, inputs.clone()));
        }
        for d in list(p, "disable")? {
            out.disable.push(target(d, "disable")?);
        }
        Ok(out)
    }

    /// overrides 換上的素材檔名：送出前跟其他素材一起檢查、上傳
    pub fn media(&self) -> Vec<&str> {
        self.overrides.iter().flat_map(|(t, inputs)| MEDIA.iter().filter(|(c, _)| *c == t.class).filter_map(|(_, k)| inputs.get(*k)?.as_str())).collect()
    }

    pub fn touches(&self, class: &str, input: &str) -> bool {
        self.overrides.iter().any(|(t, inputs)| t.class == class && inputs.contains_key(input))
    }

    pub fn apply(&self, nodes: &mut Map<String, Value>, titles: &Titles, hits: &mut Hits) -> Result<(), String> {
        hits.overrides.resize(self.overrides.len(), false);
        hits.disable.resize(self.disable.len(), false);
        for (id, n) in nodes.iter() {
            let (class, title) = (n["class_type"].as_str().unwrap_or(""), title_of(id, n, titles));
            let label = if title.is_empty() { class.to_string() } else { format!("{class}「{title}」") };
            if !hits.seen.contains(&label) {
                hits.seen.push(label);
            }
        }
        // 標題照改之前的圖認：前一條換掉檔名，不影響後一條找節點
        let names: Vec<(String, String, String)> = nodes.iter().map(|(id, n)| (id.clone(), n["class_type"].as_str().unwrap_or("").to_string(), title_of(id, n, titles))).collect();
        let find = |t: &Target| -> Vec<(String, String)> {
            names.iter().filter(|(_, c, title)| *c == t.class && (t.title.is_empty() || *title == t.title)).map(|(id, _, title)| (id.clone(), title.clone())).collect()
        };
        for (i, (t, inputs)) in self.overrides.iter().enumerate() {
            let found = find(t);
            hits.overrides[i] |= !found.is_empty();
            for (k, v) in inputs {
                if found.len() > 1 && (k.ends_with("_name") || MEDIA.contains(&(t.class.as_str(), k.as_str()))) {
                    let all: Vec<&str> = found.iter().map(|x| x.1.as_str()).collect();
                    return Err(format!("{} 有 {} 顆，換檔案要加 title 指定哪一顆：{}", t.class, found.len(), all.join("、")));
                }
                for (id, _) in &found {
                    let cur = &mut nodes[id]["inputs"];
                    if cur.get(k).is_some_and(is_link) {
                        return Err(format!("{}.{k} 接的是別的節點，不能改成固定值", t.class));
                    }
                    if cur[k.as_str()].as_str().is_some_and(|s| k == "filename_prefix" && s.starts_with("AnimaWeb/_poster/")) {
                        return Err("封面和尾格的存檔位置由繪匣管理，不能改".into());
                    }
                    cur[k.as_str()] = v.clone();
                }
            }
        }
        let mut dropped = false;
        for (i, t) in self.disable.iter().enumerate() {
            for (id, _) in find(t) {
                hits.disable[i] = true;
                dropped |= remove(nodes, &id)?;
            }
        }
        // 略過以後沒人用的載入節點一起拿掉，不用白讀檔
        while dropped {
            let idle: Vec<String> = nodes.iter().filter(|(id, n)| !OUTPUTS.contains(&n["class_type"].as_str().unwrap_or("")) && users(nodes, id).is_empty()).map(|(id, _)| id.clone()).collect();
            dropped = !idle.is_empty();
            for id in idle {
                nodes.shift_remove(&id);
            }
        }
        Ok(())
    }

    /// 全部的圖都套完以後：改值沒對到節點＝填錯（報錯）；略過沒對到＝本來就沒有這顆（提醒）
    pub fn finish(&self, hits: &Hits) -> Result<Vec<String>, String> {
        let show = |t: &Target| if t.title.is_empty() { t.class.clone() } else { format!("{}「{}」", t.class, t.title) };
        if let Some((_, (t, _))) = self.overrides.iter().enumerate().find(|(i, _)| !hits.overrides.get(*i).copied().unwrap_or(false)) {
            return Err(format!("這次的節點圖沒有 {}，改不到它。現有節點：{}", show(t), hits.seen.join("、")));
        }
        Ok(self.disable.iter().enumerate().filter(|(i, _)| !hits.disable.get(*i).copied().unwrap_or(false)).map(|(_, t)| format!("這次的節點圖本來就沒有 {}，不用略過", show(t))).collect())
    }
}

/// 略過一顆。回 true＝真的拿掉了（同一顆寫兩次、或已經被連帶拿掉就是 false）
fn remove(nodes: &mut Map<String, Value>, id: &str) -> Result<bool, String> {
    let Some(node) = nodes.get(id) else { return Ok(false) };
    let class = node["class_type"].as_str().unwrap_or("").to_string();
    if DROPPABLE.contains(&class.as_str()) {
        nodes.shift_remove(id);
        return Ok(true);
    }
    let Some((_, from)) = BYPASS.iter().find(|(c, _)| *c == class) else {
        let tip = match class.as_str() {
            "VAEDecodeAudio" => "；不要聲音請用 silent",
            "MinimaxH3LatentUpscaler3D" => "；請關掉高畫質二採",
            "SelfLiftH3Sampler" => "；請關掉 selflift",
            "MiniMaxH3RefModsLoader" => "；請略過 MiniMaxH3RefModApply",
            _ => "",
        };
        return Err(format!("{class} 不能略過：它的輸出沒有同型別的輸入可以直通，拿掉整張圖會斷線{tip}"));
    };
    if let Some(why) = bypass_block(nodes, id) {
        return Err(why);
    }
    let up = nodes[id]["inputs"][*from].clone();
    if !is_link(&up) {
        return Err(format!("{class} 不能略過：找不到可以直通的上游"));
    }
    nodes.shift_remove(id);
    for v in nodes.values_mut().filter_map(|n| n["inputs"].as_object_mut()).flat_map(|i| i.values_mut()) {
        if is_link(v) && v[0] == id {
            *v = up.clone();
        }
    }
    Ok(true)
}
