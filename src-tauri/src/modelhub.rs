//! 下載中心（2026-10-29，設計見 design\下載中心_設計.md）：C 站、魔塔（ModelScope）、RunningHub 三個來源的搜尋結果整理成同一種格式。
//! 這裡只有純邏輯（組請求、整理回應、家族對照），網路在 server\api_hub.rs。
//!
//! 魔塔、RunningHub 的搜尋是網站自己用的 API（沒有文件，2026-10-29 實測）：欄位隨時可能改，所以每個來源各寫各的，
//! 壞了只影響那一個來源；回應樣本寫在單元測試裡，改壞了測試會先叫。
//!
//! 統一的一筆（item）：
//! {source, id, kind, name, author, family, family_label, usable, base, cover, cover_nsfw, downloads, likes, size, nsfw, tags,
//!  triggers, url, description, versions: [{id, name, base, family, usable, published, triggers, files: [{name, size, sha256, url, primary}]}]}
//! 魔塔的 versions 是空的：檔案清單要另外查（/api/hub/files），C 站的檔案搜尋時就有。
use crate::families;
use serde_json::{json, Value};

/// 每個來源有哪些種類（lora、model＝主模型、vae、workflow）
pub fn kinds_of(source: &str) -> &'static [&'static str] {
    match source {
        "civitai" => &["lora", "model", "vae", "workflow"],
        "modelscope" => &["lora", "model", "vae"],
        "runninghub" => &["workflow"],
        _ => &[],
    }
}

/// 站內的家族，和它在各來源的叫法。usable＝生圖站內建流程用得到（其他家族只能靠匯入的工作流）。
/// H3 是內建影片（2026-10-30 起），模型和 LoRA 在 H3 影片台選：2026-11-10 以前標成用不了，使用者下載後以為裝了沒用
pub struct Family {
    pub id: &'static str,
    pub label: &'static str,
    /// C 站的 baseModel（第一個也拿來當 LoRA 資訊裡的 base_model，families::from_base_model 認得）
    pub civitai: &'static [&'static str],
    /// 魔塔的子底模（sub_vision_foundation，網頁版的底模篩選用的就是它，可以一次給好幾個）；None＝魔塔沒有這個底模，改用關鍵字找
    pub modelscope: Option<&'static [&'static str]>,
    pub usable: bool,
}

/// 2026-10-29 照 C 站 /api/v1/enums 查的名稱（MOSS Image Base 是舊名稱，現在 C 站只剩 MOSS Image，留著搜得到舊的）。
/// 魔塔 2026-10-30 改照網頁版的底模清單（GET /api/v1/muse/predict/unauth/defaultTemplateV2 → IMAGE／VIDEO 的 supportSDVersionList 的 sub_value）：
/// 以前用大底模（vision_foundation）篩，Qwen-Image-2.1 的正式寫法是「大底模 QWEN_IMAGE_20_B＋子底模 QWEN_IMAGE_2_1」，漏掉四成（1968／3309）
pub const FAMILIES: [Family; 10] = [
    Family { id: "anima", label: "Anima（動漫）", civitai: &["Anima", "Anima Turbo"], modelscope: None, usable: true },
    Family { id: "qwen21", label: "Qwen 2.1（編輯）", civitai: &["Qwen 2.1", "Qwen 2.1 Turbo"], modelscope: Some(&["QWEN_IMAGE_2_1", "QWEN_IMAGE_2_1_TURBO"]), usable: true },
    Family { id: "moss", label: "MOSS-Image（文生圖繪圖）", civitai: &["MOSS Image", "MOSS Image Base", "MOSS Image Turbo"], modelscope: Some(&["MOSS_IMAGE_SFT"]), usable: true },
    Family { id: "sdxl", label: "SDXL（含 Pony、Illustrious、NoobAI）", civitai: &["SDXL 1.0", "SDXL Turbo", "SDXL Lightning", "SDXL Hyper", "SDXL 1.0 LCM", "SDXL Distilled", "Pony", "Illustrious", "NoobAI"], modelscope: Some(&["SD_XL"]), usable: true },
    Family { id: "sd15", label: "SD 1.5", civitai: &["SD 1.5", "SD 1.5 Hyper", "SD 1.5 LCM"], modelscope: Some(&["SD_1_5"]), usable: false },
    Family { id: "flux", label: "Flux", civitai: &["Flux.1 D", "Flux.1 S", "Flux.1 Krea", "Flux.1 Kontext", "Flux.2 D", "Flux.2 Klein 4B", "Flux.2 Klein 4B-base", "Flux.2 Klein 9B", "Flux.2 Klein 9B-base"], modelscope: Some(&["FLUX1_DEV", "FLUX1_KONTEXT", "FLUX2_DEV", "FLUX2_KLEIN_4B", "FLUX2_KLEIN_9B", "FLUX2_KLEIN_BASE_4B", "FLUX2_KLEIN_BASE_9B"]), usable: false },
    Family { id: "krea2", label: "Krea 2", civitai: &["Krea 2", "Krea 2 Turbo"], modelscope: Some(&["KREA_2_TURBO"]), usable: true },
    Family { id: "ltx", label: "LTX-2.3（影片）", civitai: &["LTXV 2.3", "LTXV2", "LTXV"], modelscope: Some(&["LTX_VIDEO_2_3"]), usable: false },
    Family { id: "h3", label: "MiniMax H3（影片）", civitai: &["MiniMax H3"], modelscope: Some(&["MINIMAX_H3"]), usable: true },
    // 2026-11-22 MiniMax H3 Image（文生圖、多圖改圖）：C 站底模名稱照官方命名；魔塔網頁版的底模清單還沒有它的代號，先不篩
    Family { id: "mmimage", label: "MiniMax H3 Image（圖片）", civitai: &["MiniMax H3 Image"], modelscope: None, usable: true },
];

pub fn family(id: &str) -> Option<&'static Family> {
    FAMILIES.iter().find(|f| f.id == id)
}

/// C 站的 baseModel → 家族代號；表上沒有的再問 families::from_base_model（Anima、MOSS、Qwen 2.1 的變體寫法）
pub fn family_of_civitai(base: &str) -> Option<&'static str> {
    let b = base.trim();
    FAMILIES
        .iter()
        .find(|f| f.civitai.iter().any(|c| c.eq_ignore_ascii_case(b)))
        .map(|f| f.id)
        .or_else(|| families::from_base_model(b))
}

/// 魔塔的大底模（vision_foundation）→ 家族：子底模沒填（舊的模型）或不認得才用。
/// QWEN_IMAGE_20_B 底下有 Qwen-Image、2512、Edit、2.1 好幾代，光看大底模分不出來，不算
const MS_VF_FAMILY: [(&str, &str); 9] = [
    ("QWEN_IMAGE_2_1", "qwen21"),
    ("MOSS_IMAGE_SFT", "moss"),
    ("SD_XL", "sdxl"),
    ("SD_1_5", "sd15"),
    ("FLUX_1", "flux"),
    ("FLUX_2", "flux"),
    ("KREA_2", "krea2"),
    ("LTX_VIDEO", "ltx"),
    ("MINIMAX_H3", "h3"),
];

/// 魔塔的一筆 → 家族：先看子底模（網頁版篩的就是它），子底模沒填或不認得再看大底模
pub fn family_of_modelscope(sub: &str, vf: &str) -> Option<&'static str> {
    let (sub, vf) = (sub.trim(), vf.trim());
    FAMILIES
        .iter()
        .find(|f| f.modelscope.is_some_and(|s| s.contains(&sub)))
        .map(|f| f.id)
        .or_else(|| MS_VF_FAMILY.iter().find(|(k, _)| *k == vf).map(|(_, f)| *f))
}

fn usable(fam: Option<&str>) -> bool {
    fam.and_then(family).is_some_and(|f| f.usable)
}

fn label(fam: Option<&str>) -> Value {
    fam.and_then(family).map(|f| json!(f.label)).unwrap_or(Value::Null)
}

/// LoRA 存在 loras 底下哪個子資料夾：跟 C 站下載同一套（civitai::base_subdir），用家族在 C 站的第一個叫法
pub fn lora_subdir(fam: Option<&str>, base_raw: &str) -> String {
    match fam.and_then(family) {
        Some(f) => crate::civitai::base_subdir(f.civitai[0]),
        None => crate::civitai::base_subdir(if base_raw.is_empty() { "unknown" } else { base_raw }),
    }
}

/// LoRA 資訊（lora_meta）的 base_model：寫 C 站的叫法，families::lora_family 才認得出家族
pub fn meta_base(fam: Option<&str>) -> Option<&'static str> {
    fam.and_then(family).map(|f| f.civitai[0])
}

// ---------------------------------------------------------------- C 站
/// 種類 → C 站的 types（可以帶好幾個）
pub fn civitai_types(kind: &str) -> &'static [&'static str] {
    match kind {
        "lora" => &["LORA", "LoCon", "DoRA"],
        "model" => &["Checkpoint"],
        "vae" => &["VAE"],
        "workflow" => &["Workflows"],
        _ => &[],
    }
}

/// C 站 /api/v1/models 的查詢參數。family 空的＝不限底模；sort：downloads｜rating｜newest
pub fn civitai_query(kind: &str, fam: &str, q: &str, sort: &str, nsfw: bool, cursor: &str) -> Vec<(&'static str, String)> {
    civitai_query_limit(kind, fam, q, sort, nsfw, cursor, 24)
}

pub fn civitai_query_limit(
    kind: &str,
    fam: &str,
    q: &str,
    sort: &str,
    nsfw: bool,
    cursor: &str,
    limit: u32,
) -> Vec<(&'static str, String)> {
    let sort = match sort {
        "rating" => "Highest Rated",
        "newest" => "Newest",
        _ => "Most Downloaded",
    };
    let mut out: Vec<(&str, String)> = vec![
        ("limit", limit.clamp(1, 100).to_string()),
        ("sort", sort.into()),
        ("nsfw", nsfw.to_string()),
    ];
    for t in civitai_types(kind) {
        out.push(("types", (*t).into()));
    }
    // 工作流不分底模（C 站的工作流版本也有 baseModel，但常常亂填）
    if kind != "workflow" {
        for b in family(fam).map(|f| f.civitai).unwrap_or_default() {
            out.push(("baseModels", (*b).into()));
        }
    }
    if !q.trim().is_empty() {
        out.push(("query", q.trim().into()));
    }
    if !cursor.is_empty() {
        out.push(("cursor", cursor.into()));
    }
    out
}

fn civitai_file(f: &Value) -> Value {
    let size = f["sizeKB"].as_f64().map(|kb| (kb * 1024.0) as u64);
    json!({
        "name": f["name"], "size": size, "sha256": f["hashes"]["SHA256"].as_str().map(str::to_lowercase),
        "url": f["downloadUrl"], "primary": crate::py::truthy(f.get("primary")), "type": f["type"],
    })
}

/// C 站搜尋結果的一個模型 → 統一格式。fam 有給就只留那個家族的版本；一個版本都不剩就是 None
/// C 站版本的付費狀態（2026-11-06 照 /api/v1/models 實際回應：版本的 paidAccess＝{"permanent": bool, "endsAt": ISO}，
/// 舊欄位 earlyAccessDeadline 跟 endsAt 一樣；API 沒有價錢）。早鳥期過了＝免費，回 None。
/// 回 {"permanent": true}（一直要付費）或 {"permanent": false, "ends": "<ISO>"}（早鳥付費，到 ends 之後免費）
pub fn civitai_paid(v: &Value, now: chrono::DateTime<chrono::Utc>) -> Option<Value> {
    let pa = &v["paidAccess"];
    if pa["permanent"].as_bool() == Some(true) {
        return Some(json!({"permanent": true}));
    }
    let ends = pa["endsAt"].as_str().or_else(|| v["earlyAccessDeadline"].as_str())?;
    let t = chrono::DateTime::parse_from_rfc3339(ends).ok()?.with_timezone(&chrono::Utc);
    (t > now).then(|| json!({"permanent": false, "ends": ends}))
}

pub fn civitai_item(m: &Value, kind: &str, fam: &str) -> Option<Value> {
    civitai_item_at(m, kind, fam, chrono::Utc::now())
}

fn civitai_item_at(m: &Value, kind: &str, fam: &str, now: chrono::DateTime<chrono::Utc>) -> Option<Value> {
    let want = family(fam).map(|f| f.civitai);
    let versions: Vec<Value> = m["modelVersions"]
        .as_array()?
        .iter()
        .filter(|v| {
            let b = v["baseModel"].as_str().unwrap_or("");
            kind == "workflow" || want.is_none_or(|w| w.iter().any(|x| x.eq_ignore_ascii_case(b)))
        })
        .map(|v| {
            let base = v["baseModel"].as_str().unwrap_or("");
            let f = family_of_civitai(base);
            let (cover, images) = crate::lora_cover::media::civitai_gallery(v);
            json!({
                "cover": cover["url"], "cover_nsfw": cover["nsfw"].as_i64().unwrap_or(1), "images":images,
                "id": v["id"], "name": v["name"], "base": base, "family": f, "usable": usable(f), "paid": civitai_paid(v, now),
                "published": v["publishedAt"].as_str().map(|s| s.chars().take(10).collect::<String>()),
                "triggers": v.get("trainedWords").cloned().unwrap_or(json!([])),
                "files": v["files"].as_array().into_iter().flatten().map(civitai_file).collect::<Vec<_>>(),
            })
        })
        .collect();
    let first = versions.first()?.clone();
    let size = first["files"].as_array().and_then(|fs| fs.iter().find(|f| f["primary"] == true).or(fs.first())).map(|f| f["size"].clone());
    let fam_id = first["family"].as_str();
    Some(json!({
        "source": "civitai", "id": m["id"].to_string(), "kind": kind, "name": m["name"], "author": m["creator"]["username"],
        "family": first["family"], "family_label": label(fam_id), "usable": first["usable"], "base": first["base"],
        "cover": first["cover"], "cover_nsfw": first["cover_nsfw"], "images": first["images"],
        "downloads": m["stats"]["downloadCount"].as_u64().unwrap_or(0), "likes": m["stats"]["thumbsUpCount"].as_u64().unwrap_or(0),
        "size": size.unwrap_or(Value::Null), "nsfw": m["nsfw"].as_bool().unwrap_or(false),
        "tags": m["tags"].as_array().map(|t| t.iter().take(8).cloned().collect::<Vec<_>>()).unwrap_or_default(),
        "triggers": first["triggers"], "url": format!("https://civitai.com/models/{}", m["id"]),
        // 列出來的第一個版本（預設要下載的那個）要不要付費；各版本自己的在 versions[].paid
        "paid": first["paid"],
        "description": Value::Null, "versions": versions,
    }))
}

// ---------------------------------------------------------------- 魔塔
pub const MS_API: &str = "https://modelscope.cn/api/v1";

/// 魔塔的排序：popular（熱門，預設）、newest（最新）、recommend（推薦）、stars（收藏多）。
/// 2026-10-30 實測翻到底：Default、GmtModified 一筆不漏；AigcRecommend 掉 9%、StarsCount 掉 18%（同分的每頁亂排，會重複、跳過，網頁版也一樣），
/// 所以預設用 Default
fn ms_sort(sort: &str) -> &'static str {
    match sort {
        "recommend" => "AigcRecommend",
        "newest" => "GmtModified",
        "stars" | "rating" => "StarsCount",
        _ => "Default",
    }
}

/// 魔塔分類標籤的台灣用字（網頁版是簡體；2026-10-30 照 /api/v1/models/aigc/tags 抄的，不在表上的照魔塔給的名字）
const MS_TAG_ZH: [(&str, &str); 31] = [
    ("photography", "寫實攝影"),
    ("illustration-design", "插畫設計"),
    ("e-commerce-design", "電商設計"),
    ("dimension", "二次元"),
    ("3d", "3D 立體"),
    ("hand-drawn-style", "手繪風"),
    ("flat-abstraction", "扁平抽象"),
    ("other-styles", "其他風格"),
    ("architectural-design", "建築設計"),
    ("classic-painting-style", "經典繪畫風"),
    ("cg-fantasy", "CG 幻想"),
    ("logo", "Logo 圖示"),
    ("commodity", "商品"),
    ("toy-figurines", "玩具手辦"),
    ("scenery", "風景"),
    ("animal", "動物"),
    ("artware", "工藝品"),
    ("construction", "建築物"),
    ("man", "男生"),
    ("food", "食物"),
    ("woman", "女生"),
    ("automobile-traffic", "汽車交通"),
    ("sci-fi-mecha", "科幻機甲"),
    ("clothing", "服飾"),
    ("plant", "植物"),
    ("character-enhancement", "人物加強"),
    ("art-style-strong", "畫風加強"),
    ("other-functions", "其他功能"),
    ("picture-control", "畫面控制"),
    ("main-strong", "主體加強"),
    ("character-strong", "角色加強"),
];

/// 標籤分組（音樂的標籤生圖用不到，不列）
const MS_TAG_GROUPS: [(&str, &str); 3] = [("designStyle", "風格"), ("contentElement", "內容"), ("modelFunction", "功能")];

/// /api/v1/models/aigc/tags 的回應 → [{tag, label, group}]：照分組、再照魔塔的排序（IsTop 大的在前）
pub fn ms_tags(v: &Value) -> Result<Vec<Value>, String> {
    if let Some(e) = ms_fail(v) {
        return Err(e);
    }
    let list = v["Data"]["data"].as_array().ok_or("魔塔的分類標籤看不懂（沒有 Data.data）")?;
    let mut out = vec![];
    for (ty, group) in MS_TAG_GROUPS {
        let mut g: Vec<&Value> = list.iter().filter(|t| t["TagType"] == ty && t["IsDeleted"].as_i64().unwrap_or(0) == 0).collect();
        g.sort_by_key(|t| std::cmp::Reverse(t["IsTop"].as_i64().unwrap_or(0)));
        for t in g {
            let Some(tag) = t["Tag"].as_str().filter(|x| ms_tag_ok(x)) else { continue };
            let label = MS_TAG_ZH.iter().find(|(k, _)| *k == tag).map(|(_, v)| (*v).to_string()).or_else(|| t["ChineseName"].as_str().map(str::to_string)).unwrap_or_else(|| tag.to_string());
            out.push(json!({"tag": tag, "label": label, "group": group}));
        }
    }
    Ok(out)
}

/// 魔塔的分類標籤代號（網頁版上面那排「写实摄影、二次元…」，清單在 /api/v1/models/aigc/tags）：小寫英數和 -
pub fn ms_tag_ok(tag: &str) -> bool {
    !tag.is_empty() && tag.len() <= 60 && tag.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

/// PUT /api/v1/dolphin/models 的請求內容，跟網頁版組的一樣：底模送 sub_vision_foundation contains（大底模固定 all）；
/// Anima 魔塔沒有這個底模，改成在關鍵字前面加「anima」（魔塔的關鍵字是整個詞比對、好幾個詞要全中）。
/// tag＝分類標籤（aigc_official_tags contains），空的或不像代號就不篩；size＝一頁幾筆（魔塔最多 100）
pub fn ms_body(kind: &str, fam: &str, q: &str, page: u32, size: u32, sort: &str, tag: &str) -> Value {
    let aigc = match kind {
        "model" => "Checkpoint",
        "vae" => "VAE",
        _ => "LoRA",
    };
    let f = family(fam);
    let name = match f {
        Some(f) if f.modelscope.is_none() => format!("{} {}", f.id, q.trim()).trim().to_string(),
        _ => q.trim().to_string(),
    };
    let sc = |cat: &str, v: &str| json!({"category": cat, "DateType": "string", "predicate": "equal", "StringValue": v});
    let mut crit: Vec<Value> = vec![];
    if let Some(subs) = f.and_then(|f| f.modelscope) {
        crit.push(json!({"category": "sub_vision_foundation", "predicate": "contains", "values": subs}));
    }
    if ms_tag_ok(tag) {
        crit.push(json!({"category": "aigc_official_tags", "predicate": "contains", "values": [tag]}));
    }
    json!({
        "PageSize": size.clamp(1, 100), "PageNumber": page.max(1), "SortBy": ms_sort(sort), "Target": "", "IsAigc": true, "ImgUrl": "",
        "Name": name, "SingleCriterion": [sc("aigc_type", aigc), sc("vision_foundation", "all")], "Criterion": crit, "IsStar": false,
    })
}

/// 魔塔圖片加縮圖參數（跟網頁版一樣寬 500；動圖不轉 webp），只動 resources.modelscope.cn 的
pub(crate) fn ms_thumb(u: &str) -> String {
    if crate::lora_cover::media::is_clip(u, "") || crate::lora_cover::media::maybe_animated(u) { return u.to_string(); }
    if !u.starts_with("https://resources.modelscope.cn/") || u.contains('?') {
        return u.to_string();
    }
    format!("{u}?x-oss-process=image/resize,w_500/format,webp/quality,Q_60")
}

/// 觸發詞：最外層 TriggerWords（陣列），沒有就看 MuseInfo 每個版本的 triggerWords（是一段 JSON 字串，例如 "[\"xxx\"]"）
fn ms_triggers(m: &Value) -> Vec<String> {
    let clean = |a: &[Value]| -> Vec<String> { a.iter().filter_map(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).map(str::to_string).collect() };
    let top = m["TriggerWords"].as_array().map(|a| clean(a)).unwrap_or_default();
    if !top.is_empty() {
        return top;
    }
    let mut out: Vec<String> = vec![];
    for v in m["MuseInfo"]["versions"].as_array().into_iter().flatten() {
        let tw = &v["modelVersion"]["triggerWords"];
        let list = match tw {
            Value::String(s) => serde_json::from_str::<Vec<Value>>(s).map(|a| clean(&a)).unwrap_or_else(|_| s.split(',').map(str::trim).filter(|x| !x.is_empty()).map(str::to_string).collect()),
            Value::Array(a) => clean(a),
            _ => vec![],
        };
        for t in list {
            if !out.contains(&t) {
                out.push(t);
            }
        }
    }
    out
}

/// 魔塔回的不是成功：拿它的 Message（中文）
fn ms_fail(v: &Value) -> Option<String> {
    (v["Success"] == false || v["Code"].as_i64().is_some_and(|c| c != 200 && c != 0))
        .then(|| format!("魔塔回應錯誤：{}", v["Message"].as_str().unwrap_or("（沒有說明）")))
}

/// 搜尋回應 → (items, 總筆數)
pub fn ms_items(v: &Value, kind: &str, fam: &str) -> Result<(Vec<Value>, u64), String> {
    if let Some(e) = ms_fail(v) {
        return Err(e);
    }
    let d = &v["Data"]["Model"];
    let list = d["Models"].as_array().ok_or("魔塔回應看不懂（沒有 Data.Model.Models），可能是網站改版：先到魔塔網頁版找")?;
    // 沒有底模標籤、靠關鍵字找的家族（Anima）：關鍵字也會撈到別的底模（例如 Krea 2 的「anima 風」LoRA），只留真的是這個家族的
    let by_keyword = family(fam).is_some_and(|f| f.modelscope.is_none());
    let items = list.iter().map(|m| ms_item(m, kind, by_keyword)).filter(|it| !by_keyword || it["family"] == fam).collect();
    Ok((items, d["TotalCount"].as_u64().unwrap_or(0)))
}

/// 名字明寫了別的底模（krea2-anima、qwen-2511-anima、ZIB-anima、Klein_…）。短的字要整個詞才算，不然 ponytail、swan 會被當成 Pony、Wan
fn names_other_family(lname: &str) -> bool {
    ["z-image", "z_image", "zimage"].iter().any(|k| lname.contains(k))
        || lname.split(|c: char| !c.is_alphanumeric()).any(|t| {
            ["krea", "qwen", "flux", "sdxl", "illustrious", "noob", "klein"].iter().any(|k| t.contains(k))
                || ["pony", "moss", "wan", "ltx", "zib"].iter().any(|k| t.strip_prefix(k).is_some_and(|r| r.is_empty() || r.starts_with(|c: char| c.is_ascii_digit())))
        })
}

/// by_keyword＝這次是在找靠關鍵字的家族（Anima）：說明寫到 anima 的也算（魔塔的關鍵字會比對說明）
fn ms_item(m: &Value, kind: &str, by_keyword: bool) -> Value {
    let (owner, name) = (m["Path"].as_str().unwrap_or(""), m["Name"].as_str().unwrap_or(""));
    let shown = m["ChineseName"].as_str().filter(|s| !s.trim().is_empty()).unwrap_or(name);
    let vf = m["VisionFoundation"].as_str().unwrap_or("");
    let muse = &m["MuseInfo"];
    // 子底模：最外層的 SubVisionFoundation（網頁版篩的就是它），沒有再看 MuseInfo
    let sub = m["SubVisionFoundation"].as_str().filter(|s| !s.trim().is_empty()).or_else(|| muse["stableDiffusionSubVersion"].as_str()).unwrap_or("");
    // 底模的顯示名稱（網頁版卡片上那個「MOSS-Image-SFT」「Krea-2-Turbo」），沒有就用代號
    let base = [&muse["stableDiffusionSubVersionDesc"], &muse["stableDiffusionVersionDesc"]].iter().find_map(|v| v.as_str().filter(|s| !s.trim().is_empty())).unwrap_or(vf);
    // Anima：魔塔沒有這個底模可選，作者只好亂標（2026-10-30 實際看到：SD 1.5、SDXL、Z-Image、FLUX.2 都有；bskff 的說明直接寫「这选不了Anima基础模型」），
    // 所以標籤不能信。名字寫 anima（找 Anima 時說明寫到也算）就當 Anima（猜的，family_guess 標出來），名字明寫別的底模的才不算
    let lname = format!("{} {}", shown.to_lowercase(), name.to_lowercase());
    let hit = lname.contains("anima") || (by_keyword && m["Description"].as_str().is_some_and(|d| d.to_lowercase().contains("anima")));
    let anima_guess = hit && !names_other_family(&lname);
    let f = if anima_guess { Some("anima") } else { family_of_modelscope(sub, vf) };
    // 封面：網頁版用的是 MuseInfo 每個版本的 coverImages（最外層的 CoverImages 幾乎都是空的）
    let images: Vec<Value> = muse["versions"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|v| v["coverImages"].as_array().into_iter().flatten())
        .chain(m["CoverImages"].as_array().into_iter().flatten())
        .filter_map(|c| {
            let u = c.as_str().or_else(|| c["url"].as_str()).or_else(|| c["Url"].as_str())?.trim();
            if !u.starts_with("https://") { return None; }
            let kind = c["type"].as_str().or_else(|| c["Type"].as_str()).unwrap_or("");
            let video = crate::lora_cover::media::is_clip(u, kind);
            let url = if video { u.to_owned() } else { ms_thumb(u) };
            Some(crate::lora_cover::media::sample(&url, 1, video))
        })
        .take(6)
        .collect();
    let likes = muse["model"]["favoriteCount"].as_u64().or(m["Stars"].as_u64()).unwrap_or(0);
    json!({
        "source": "modelscope", "id": format!("{owner}/{name}"), "kind": kind, "name": shown, "author": owner,
        "family": f, "family_label": label(f), "usable": usable(f), "family_guess": anima_guess && !vf.is_empty() && vf != "all",
        "base": base, "cover": images.first().map(|i| i["url"].clone()), "images": images, "cover_nsfw": 1,
        "downloads": m["Downloads"].as_u64().unwrap_or(0), "likes": likes, "gens": muse["genImageCount"].as_u64().unwrap_or(0),
        "size": m["StorageSize"].as_u64(), "nsfw": false,
        "tags": m["Tags"].as_array().map(|t| t.iter().take(8).cloned().collect::<Vec<_>>()).unwrap_or_default(),
        "triggers": ms_triggers(m), "url": format!("https://modelscope.cn/models/{owner}/{name}"),
        "description": m["Description"].as_str().filter(|s| !s.trim().is_empty()), "license": m["License"], "versions": [],
    })
}

/// 魔塔的模型代號（作者/名稱）：只收英數、- _ .，擋掉 ..（會拼進網址路徑）
pub fn ms_id_ok(id: &str) -> bool {
    let mut parts = id.split('/');
    let ok = |s: &str| !s.is_empty() && s != "." && s != ".." && s.len() <= 120 && s.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'));
    matches!((parts.next(), parts.next(), parts.next()), (Some(a), Some(b), None) if ok(a) && ok(b))
}

/// 網址路徑的一段：英數和 -_.~ 以外的都 %XX（中文檔名、空白）
fn pct(seg: &str) -> String {
    seg.bytes()
        .map(|b| if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') { (b as char).to_string() } else { format!("%{b:02X}") })
        .collect()
}

/// 下載網址：https://modelscope.cn/models/作者/名稱/resolve/master/檔案路徑（公開模型免金鑰，2026-10-29 實測 200）
pub fn ms_download_url(id: &str, path: &str) -> String {
    let p: Vec<String> = path.split('/').filter(|s| !s.is_empty()).map(pct).collect();
    format!("https://modelscope.cn/models/{id}/resolve/master/{}", p.join("/"))
}

/// 檔案清單回應（GET /api/v1/models/作者/名稱/repo/files?Revision=master&Recursive=true）→ 模型檔
pub fn ms_files(v: &Value, id: &str) -> Result<Vec<Value>, String> {
    if let Some(e) = ms_fail(v) {
        return Err(e);
    }
    let files = v["Data"]["Files"].as_array().ok_or("魔塔回應看不懂（沒有 Data.Files）")?;
    let mut out: Vec<Value> = files
        .iter()
        .filter(|f| f["Type"] == "blob")
        .filter_map(|f| {
            let path = f["Path"].as_str()?;
            crate::model_dirs::is_model_file(std::path::Path::new(path)).then(|| {
                json!({"name": path.rsplit('/').next().unwrap_or(path), "path": path, "size": f["Size"].as_u64(),
                       "sha256": f["Sha256"].as_str().filter(|s| !s.is_empty()).map(str::to_lowercase),
                       "url": ms_download_url(id, path), "primary": false})
            })
        })
        .collect();
    // 最大的那個當主要檔（LoRA 庫常常附好幾個步數的存檔，最大的通常是主模型）
    if let Some(i) = (0..out.len()).max_by_key(|&i| out[i]["size"].as_u64().unwrap_or(0)) {
        out[i]["primary"] = json!(true);
    }
    Ok(out)
}

// ---------------------------------------------------------------- RunningHub
/// POST https://www.runninghub.cn/api/sku/list（網站自己用的，不用登入）
pub fn rh_body(q: &str, page: u32) -> Value {
    json!({"categoryType": "WORKFLOW", "tagIds": [], "search": q.trim(), "categoryTagIds": [], "owners": [], "isCollected": false,
           "region": "", "isWhitelist": false, "pageNum": page.max(1), "pageSize": 24})
}

pub fn rh_items(v: &Value) -> Result<(Vec<Value>, u64), String> {
    if v["code"].as_i64() != Some(0) {
        return Err(format!("RunningHub 回應錯誤：{}", v["msg"].as_str().unwrap_or("（沒有說明）")));
    }
    let page = &v["data"]["page"];
    let list = page["records"].as_array().ok_or("RunningHub 回應看不懂（沒有 data.page.records），可能是網站改版：先到 RunningHub 網頁版找")?;
    let items = list
        .iter()
        .filter_map(|r| {
            let id = r["id"].as_str().map(str::to_string).or_else(|| r["id"].as_u64().map(|n| n.to_string()))?;
            id.chars().all(|c| c.is_ascii_digit()).then(|| {
                json!({
                    "source": "runninghub", "id": id, "kind": "workflow", "name": r["name"], "author": Value::Null,
                    "family": Value::Null, "family_label": Value::Null, "usable": true, "base": r["categoryName"],
                    "cover": r["backgroundUrl"], "cover_nsfw": 1, "downloads": r["runCount"].as_str().and_then(|s| s.parse::<u64>().ok()).or(r["runCount"].as_u64()).unwrap_or(0),
                    "likes": 0, "size": Value::Null, "nsfw": false, "tags": [], "triggers": [],
                    "url": format!("https://www.runninghub.cn/post/{id}"),
                    "description": r["description"].as_str().filter(|s| !s.trim().is_empty()), "versions": [],
                })
            })
        })
        .collect();
    Ok((items, page["total"].as_u64().unwrap_or(0)))
}

// ---------------------------------------------------------------- 讀圖片參數：自動尋找缺少的 LoRA
/// 去掉路徑與模型副檔名後的小寫主檔名（用於比對是否為同一個 LoRA）
pub fn lora_stem(raw: &str) -> String {
    let base = raw.trim().rsplit(['/', '\\']).next().unwrap_or("").trim();
    let low = base.to_lowercase();
    for ext in [".safetensors", ".ckpt", ".pt", ".pth", ".bin", ".gguf"] {
        if let Some(s) = low.strip_suffix(ext) {
            return s.to_string();
        }
    }
    low
}

/// 去掉路徑、副檔名與常見分隔符號的小寫精簡主檔名（容許 `-` / `_` / 空白差異）
pub fn lora_compact_stem(raw: &str) -> String {
    lora_stem(raw)
        .chars()
        .filter(|c| c.is_alphanumeric() || is_cjk(*c))
        .collect()
}

/// 從 LoRA 的相對路徑前綴（如 `moss\foo.safetensors`、`qwen21/bar.safetensors`）推論家族
pub fn infer_family_from_lora_path(raw: &str) -> Option<&'static str> {
    let trimmed = raw.trim();
    let (dir, _) = trimmed.rsplit_once(['/', '\\'])?;
    let first = dir.split(['/', '\\']).next()?.trim().to_lowercase();
    if first.is_empty() {
        return None;
    }
    if let Some(f) = family(&first) {
        return Some(f.id);
    }
    infer_family_from_model_name(&first)
}

/// 從圖片讀出的主模型檔名猜測目標家族（幫助 C 站／魔塔搜 LoRA 提準）
pub fn infer_family_from_model_name(model: &str) -> Option<&'static str> {
    let m = model.trim().to_lowercase();
    if m.is_empty() {
        return None;
    }
    if m.contains("moss") {
        return Some("moss");
    }
    if m.contains("qwen") && (m.contains("2.1") || m.contains("2_1") || m.contains("21")) {
        return Some("qwen21");
    }
    if m.contains("krea") {
        return Some("krea2");
    }
    if m.contains("anima") {
        return Some("anima");
    }
    if m.contains("minimax") && m.contains("image") {
        return Some("mmimage");
    }
    if m.contains("minimax") || m.contains("10eros") || m.contains("h3_") {
        return Some("h3");
    }
    if m.contains("flux") {
        return Some("flux");
    }
    if m.contains("sdxl") || m.contains("illustrious") || m.contains("noobai") || m.contains("pony") {
        return Some("sdxl");
    }
    if m.contains("sd15") || m.contains("sd_1_5") || m.contains("sd1.5") {
        return Some("sd15");
    }
    None
}

fn is_cjk(c: char) -> bool {
    matches!(c as u32, 0x4E00..=0x9FFF | 0x3400..=0x4DBF | 0xF900..=0xFAFF)
}

pub fn has_cjk(s: &str) -> bool {
    s.chars().any(is_cjk)
}

fn strip_cn_prefix(seg: &str) -> &str {
    for p in ["触发词", "觸發詞", "画风", "畫風", "风格", "風格", "优化", "優化", "加速", "角色", "人物", "人像", "写实", "寫實", "光影", "细节", "細節"] {
        if let Some(rest) = seg.strip_prefix(p) {
            let r = rest.trim_start_matches([':', '：', '-', '_', ' ']);
            if !r.is_empty() {
                return r;
            }
        }
    }
    seg
}

fn is_noise_segment(seg: &str) -> bool {
    let low = seg.trim().to_lowercase();
    if low.is_empty() {
        return true;
    }
    if matches!(
        low.as_str(),
        "lora" | "lyco" | "locon" | "dora" | "style" | "styles" | "turbo" | "fast" | "fp8" | "fp16"
            | "bf16" | "int4" | "int8" | "sft" | "base" | "v1" | "v2" | "v3" | "v4" | "v1.0"
            | "v2.0" | "v1.5" | "final" | "comfy" | "comfyui" | "timestep" | "timesteps" | "ckpt"
            | "checkpoint" | "ema" | "model" | "weights" | "weight" | "latest" | "last" | "train"
            | "trained" | "rank" | "alpha"
            | "加速" | "画风" | "畫風" | "优化" | "優化" | "风格" | "風格" | "角色" | "人物"
            | "写实" | "寫實" | "触发词" | "觸發詞"
    ) {
        return true;
    }
    // 純數字（如 000020、1500、2026）
    if low.chars().all(|c| c.is_ascii_digit()) {
        return true;
    }
    // 訓練步數與輪次標記：step1495 / step000150 / steps35 / 35steps / epoch0150 / ep10 / e10 / st8000 / c1
    for prefix in ["steps", "step", "epoch", "ep", "st", "cfg", "dim", "v"] {
        if let Some(rest) = low.strip_prefix(prefix) {
            if !rest.is_empty() && rest.chars().all(|c| c.is_ascii_digit() || c == '.') {
                return true;
            }
        }
    }
    if let Some(rest) = low.strip_suffix("steps").or_else(|| low.strip_suffix("step")) {
        if !rest.is_empty() && rest.chars().all(|c| c.is_ascii_digit()) {
            return true;
        }
    }
    if let Some(rest) = low.strip_prefix('c').or_else(|| low.strip_prefix('e')) {
        if !rest.is_empty() && rest.len() <= 4 && rest.chars().all(|c| c.is_ascii_digit()) {
            return true;
        }
    }
    // LoRA rank/alpha 標記：r16a16 / r32a16
    if let Some(rest) = low.strip_prefix('r') {
        if let Some((a, b)) = rest.split_once('a') {
            if !a.is_empty() && !b.is_empty() && a.chars().all(|c| c.is_ascii_digit()) && b.chars().all(|c| c.is_ascii_digit()) {
                return true;
            }
        }
    }
    false
}

/// 辨識底模／家族名稱詞：C 站查詢已帶 baseModels 時，這些詞塞進 query 會造成 OR 洗版
fn is_family_token(seg: &str) -> bool {
    matches!(
        seg.trim().to_lowercase().as_str(),
        "moss" | "mossimage" | "anima" | "qwen" | "qwen21" | "krea" | "krea2" | "sdxl" | "sd15"
            | "flux" | "flux1" | "flux2" | "ilxl" | "il" | "pony" | "ponyxl" | "illustrious"
            | "noobai" | "noob" | "ltx" | "ltxv" | "minimax" | "h3" | "image"
    )
}

/// 拆分黏在字尾的版本號（如 RBEv2 -> RBE、nai5v2 -> nai5）；前面至少要有 2 個字母避免誤拆
fn strip_trailing_version(seg: &str) -> Option<&str> {
    let bytes = seg.as_bytes();
    let v_pos = bytes.iter().rposition(|&b| b == b'v' || b == b'V')?;
    let head = &seg[..v_pos];
    let tail = &seg[v_pos + 1..];
    if head.len() >= 2
        && head.chars().filter(|c| c.is_ascii_alphabetic()).count() >= 2
        && !tail.is_empty()
        && tail.chars().all(|c| c.is_ascii_digit() || c == '.')
        && tail.chars().any(|c| c.is_ascii_digit())
    {
        Some(head)
    } else {
        None
    }
}

/// 把 LoRA 檔名整理成 1～4 組由精準到寬鬆的搜尋關鍵字（適用中文與英文命名）。
/// 當已知目標家族（want_fam）或檔名含其他實詞時，會自動排除底模家族毒詞（如 moss、anima），
/// 避免 Civitai 搜尋把整個底模的熱門模型塞滿前 24 筆。
pub fn lora_search_terms(raw_name: &str) -> Vec<String> {
    lora_search_terms_for(raw_name, None)
}

pub fn lora_search_terms_for(raw_name: &str, want_fam: Option<&str>) -> Vec<String> {
    let base = raw_name.trim().rsplit(['/', '\\']).next().unwrap_or("").trim();
    let stem = {
        let mut s = base;
        for ext in [".safetensors", ".ckpt", ".pt", ".pth", ".bin", ".gguf", ".SAFETENSORS"] {
            if let Some(stripped) = s.strip_suffix(ext) {
                s = stripped;
                break;
            }
        }
        s.trim()
    };
    if stem.is_empty() {
        return vec![];
    }

    let raw_segs: Vec<&str> = stem
        .split(['_', '-', ' ', '(', ')', '[', ']', '【', '】', '（', '）'])
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();

    let mut cjk_terms: Vec<String> = vec![];
    let mut latin_terms: Vec<String> = vec![];
    let mut kept: Vec<String> = vec![];
    let mut core_no_fam: Vec<String> = vec![];
    let mut stripped_versions: Vec<String> = vec![];

    let push_ci = |list: &mut Vec<String>, s: &str| {
        if !list.iter().any(|x| x.eq_ignore_ascii_case(s)) {
            list.push(s.to_string());
        }
    };

    for seg in raw_segs {
        let cleaned = strip_cn_prefix(seg).trim();
        if cleaned.is_empty() || is_noise_segment(cleaned) {
            continue;
        }
        push_ci(&mut kept, cleaned);
        if !is_family_token(cleaned) {
            push_ci(&mut core_no_fam, cleaned);
            if let Some(head) = strip_trailing_version(cleaned) {
                if !is_noise_segment(head) && !is_family_token(head) {
                    push_ci(&mut stripped_versions, head);
                }
            }
        }
        if has_cjk(cleaned) {
            push_ci(&mut cjk_terms, cleaned);
        } else if cleaned.len() >= 3 && cleaned.chars().any(|c| c.is_ascii_alphabetic()) && !is_family_token(cleaned) {
            push_ci(&mut latin_terms, cleaned);
        }
    }

    let mut out: Vec<String> = vec![];
    let mut push_uniq = |s: String| {
        let t = s.trim().to_string();
        if !t.is_empty() && !out.iter().any(|x| x.eq_ignore_ascii_case(&t)) {
            out.push(t);
        }
    };

    // 若原檔名含中文＋英文代號（如「优化_暖阳辉光_Afterlight」），優先搜最核心的中文詞與英文詞
    if !cjk_terms.is_empty() {
        if let Some(best_cn) = cjk_terms.iter().max_by_key(|s| s.chars().count()) {
            push_uniq(best_cn.clone());
        }
        if !latin_terms.is_empty() {
            push_uniq(latin_terms.join(" "));
        }
        if core_no_fam.len() >= 2 {
            push_uniq(core_no_fam.iter().take(2).cloned().collect::<Vec<_>>().join(" "));
        } else if kept.len() >= 2 {
            push_uniq(kept.iter().take(2).cloned().collect::<Vec<_>>().join(" "));
        }
    } else if !core_no_fam.is_empty() {
        // 已知家族或有實詞時，先把去掉家族毒詞（moss/anima…）的精簡片語放最前
        if !stripped_versions.is_empty() && core_no_fam.len() == 1 {
            push_uniq(stripped_versions[0].clone());
        }
        if core_no_fam.len() <= 3 {
            push_uniq(core_no_fam.join(" "));
        } else {
            push_uniq(core_no_fam.iter().take(3).cloned().collect::<Vec<_>>().join(" "));
        }
        if core_no_fam.len() >= 2 {
            push_uniq(core_no_fam.iter().take(2).cloned().collect::<Vec<_>>().join(" "));
            // 單一最具辨識度的長詞（例如 masterpieces、nyte、kieed）
            if let Some(longest) = core_no_fam
                .iter()
                .filter(|s| s.chars().count() >= 4 && s.chars().any(|c| c.is_ascii_alphabetic()))
                .max_by_key(|s| s.chars().count())
            {
                push_uniq(longest.clone());
            }
        }
        for sv in &stripped_versions {
            push_uniq(sv.clone());
        }
    } else if !kept.is_empty() {
        push_uniq(kept.join(" "));
        if kept.len() > 2 {
            push_uniq(kept.iter().take(2).cloned().collect::<Vec<_>>().join(" "));
        }
    }

    drop(push_uniq);
    // 只有在還沒任何乾淨詞，或沒帶已知家族時，才把原始 stem 當保底詞（避免把 moss-masterpieces-moss-timestep 原樣送去洗版）
    if out.is_empty() || want_fam.is_none() {
        let fallback = stem.replace('_', " ");
        let t = fallback.trim().to_string();
        if !t.is_empty() && !out.iter().any(|x| x.eq_ignore_ascii_case(&t)) {
            out.push(t);
        }
    }
    out.truncate(4);
    out
}

/// 計算某個來源候選檔案跟目標 LoRA 名稱的相符分數（0～95；100 保留給 Hash／VersionId）
pub fn score_lora_candidate(
    want_name: &str,
    want_family: Option<&str>,
    item_title: &str,
    item_family: Option<&str>,
    file_name: &str,
) -> (u32, &'static str) {
    let want = lora_stem(want_name);
    let fname = lora_stem(file_name);
    if !want.is_empty() && !fname.is_empty() && want == fname {
        return (95, "exact_file");
    }

    let hay = format!("{} {}", item_title.to_lowercase(), fname);
    let terms = lora_search_terms_for(want_name, want_family);
    let mut score: u32 = 20;

    let want_compact = lora_compact_stem(want_name);
    let fname_compact = lora_compact_stem(file_name);
    if !want_compact.is_empty() && want_compact == fname_compact && want_compact.chars().count() >= 4 {
        return (94, "exact_file");
    }

    if !want.is_empty() && (fname.contains(&want) || want.contains(&fname)) && fname.chars().count() >= 4 {
        score += 48;
    } else {
        let mut hits = 0u32;
        for t in &terms {
            let tl = t.to_lowercase();
            if tl.chars().count() >= 2 && hay.contains(&tl) {
                hits += 1;
            }
        }
        if hits > 0 {
            score += (hits * 24).min(56);
        }
    }

    if let (Some(wf), Some(cf)) = (want_family, item_family) {
        if wf == cf {
            score += 12;
        } else {
            score = score.saturating_sub(18);
        }
    }

    (score.min(88), "keyword")
}

/// 把 Civitai `/model-versions/{id}` 或 `/by-hash/{hash}` 的單筆版本 JSON 轉成 resolve_lora／resolve_asset 候選物件
pub fn civitai_version_match(ver: &Value, match_kind: &'static str) -> Option<Value> {
    civitai_version_match_kind(ver, "lora", match_kind)
}

pub fn civitai_version_match_kind(ver: &Value, kind: &str, match_kind: &'static str) -> Option<Value> {
    let model_id = ver["modelId"].as_i64()?;
    let version_id = ver["id"].as_i64()?;
    let model = &ver["model"];
    let mtype = model["type"].as_str().unwrap_or("");
    let type_ok = match kind {
        "model" => mtype.is_empty() || mtype.eq_ignore_ascii_case("checkpoint"),
        "vae" => mtype.is_empty() || mtype.eq_ignore_ascii_case("vae"),
        _ => mtype.is_empty() || mtype.eq_ignore_ascii_case("lora") || mtype.eq_ignore_ascii_case("locon") || mtype.eq_ignore_ascii_case("dora"),
    };
    if !type_ok {
        return None;
    }
    let files: Vec<&Value> = ver["files"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|f| f["name"].as_str().is_some_and(|n| crate::model_dirs::is_model_file(std::path::Path::new(n))))
        .collect();
    let f = files
        .iter()
        .copied()
        .find(|f| f["primary"] == true)
        .or_else(|| files.first().copied())?;
    let fname = f["name"].as_str()?;
    let base = ver["baseModel"].as_str().unwrap_or("");
    let fam = family_of_civitai(base);
    let size = f["sizeKB"].as_f64().map(|k| (k * 1024.0) as u64);
    let sha256 = f["hashes"]["SHA256"].as_str().map(str::to_lowercase);
    let dl_url = f["downloadUrl"].as_str().unwrap_or("");
    let title = model["name"].as_str().or_else(|| ver["name"].as_str()).unwrap_or(fname);
    let image = ver["images"].as_array().and_then(|a| a.first()).and_then(|i| i["url"].as_str());
    let file_obj = json!({
        "name": fname, "size": size, "sha256": sha256, "url": dl_url, "primary": true,
    });
    Some(json!({
        "source": "civitai",
        "source_label": "C 站",
        "id": model_id.to_string(),
        "version": version_id,
        "exact": true,
        "match_kind": match_kind,
        "score": 100,
        "title": title,
        "author": Value::Null,
        "url": format!("https://civitai.com/models/{model_id}?modelVersionId={version_id}"),
        "image": image,
        "family": fam,
        "family_label": fam.and_then(family).map(|x| x.label),
        "base": base,
        "downloads": ver["stats"]["downloadCount"].as_u64().unwrap_or(0),
        "file": file_obj,
        "download": {
            "source": "civitai",
            "id": model_id.to_string(),
            "kind": kind,
            "family": fam.unwrap_or(""),
            "base": base,
            "version": version_id,
            "file": { "name": fname, "size": size, "sha256": sha256, "url": dl_url },
        },
    }))
}

#[cfg(test)]
mod tests {
    #[test]
    fn mmimage_is_a_separate_download_family() {
        assert!(super::family("mmimage").is_some_and(|f| f.usable));
        assert_eq!(super::family_of_civitai("MiniMax H3 Image"), Some("mmimage"));
        assert_eq!(super::family_of_civitai("MiniMax H3"), Some("h3"));
        assert_eq!(crate::families::from_base_model("MiniMax H3 Image"), Some("mmimage"));
        assert_eq!(crate::setup::pack_of("vae/minimax_h3_image_vae_fp16.safetensors"), "mmimage");
    }

    use super::*;

    #[test]
    fn families_map_both_ways() {
        assert_eq!(family_of_civitai("Qwen 2.1"), Some("qwen21"));
        assert_eq!(family_of_civitai("MOSS Image Base"), Some("moss"));
        assert_eq!(family_of_civitai("Illustrious"), Some("sdxl"));
        assert_eq!(family_of_civitai("Qwen"), None); // 第一代 Qwen-Image，架構不同
        // 魔塔：子底模優先（Qwen-Image-2.1 正式寫法是大底模 QWEN_IMAGE_20_B＋子底模 QWEN_IMAGE_2_1），沒填才看大底模
        assert_eq!(family_of_modelscope("QWEN_IMAGE_2_1", "QWEN_IMAGE_20_B"), Some("qwen21"));
        assert_eq!(family_of_modelscope("QWEN_IMAGE_2_1_TURBO", "QWEN_IMAGE_2_1_TURBO"), Some("qwen21"));
        assert_eq!(family_of_modelscope("QWEN_IMAGE_2512", "QWEN_IMAGE_20_B"), None);
        assert_eq!(family_of_modelscope("", "QWEN_IMAGE_2_1"), Some("qwen21"));
        assert_eq!(family_of_modelscope("FLUX2_KLEIN_9B", "FLUX_2"), Some("flux"));
        assert_eq!(family_of_modelscope("", "LTX_VIDEO"), Some("ltx"));
        assert_eq!(family_of_modelscope("", ""), None);
        assert_eq!(lora_subdir(Some("qwen21"), ""), "qwen21");
        assert_eq!(lora_subdir(Some("anima"), ""), "");
        assert!(lora_subdir(None, "Wan Video").starts_with("other"));
        assert_eq!(meta_base(Some("moss")), Some("MOSS Image"));
        // 下載下來的 LoRA 資訊寫的 base_model 要讓 families 認得（H3 是影片，不進生圖的 LoRA 選單，H3 影片台看檔頭認）
        assert!(family("h3").is_some_and(|f| f.usable) && !family("ltx").is_some_and(|f| f.usable));
        for f in FAMILIES.iter().filter(|f| f.usable && f.id != "h3") {
            assert_eq!(families::from_base_model(f.civitai[0]), Some(f.id), "{}", f.id);
        }
    }

    #[test]
    fn civitai_paid_versions() {
        // 2026-11-06 C 站實際回應的格式（模型 3032115 版本 3444766：早鳥到 11/13）
        let now = chrono::DateTime::parse_from_rfc3339("2026-11-06T12:00:00Z").unwrap().with_timezone(&chrono::Utc);
        let early = json!({"paidAccess": {"permanent": false, "endsAt": "2026-11-13T12:05:58.857Z"}, "earlyAccessDeadline": "2026-11-13T12:05:58.857Z"});
        assert_eq!(civitai_paid(&early, now), Some(json!({"permanent": false, "ends": "2026-11-13T12:05:58.857Z"})));
        // 早鳥期過了＝免費
        let later = chrono::DateTime::parse_from_rfc3339("2026-11-14T00:00:00Z").unwrap().with_timezone(&chrono::Utc);
        assert_eq!(civitai_paid(&early, later), None);
        assert_eq!(civitai_paid(&json!({"paidAccess": {"permanent": true, "endsAt": null}}), later), Some(json!({"permanent": true})));
        // 只有舊欄位、或完全沒有
        assert!(civitai_paid(&json!({"earlyAccessDeadline": "2026-11-10T00:00:00Z"}), now).is_some());
        assert_eq!(civitai_paid(&json!({"paidAccess": null, "availability": "Public"}), now), None);
        let m = json!({"id": 9, "name": "Lemon", "creator": {"username": "u"}, "stats": {},
            "modelVersions": [
                {"id": 3, "name": "v1", "baseModel": "Anima", "paidAccess": {"permanent": false, "endsAt": "2026-11-13T12:05:58.857Z"}, "files": [], "images": []},
                {"id": 4, "name": "v0", "baseModel": "Anima", "paidAccess": null, "files": [], "images": []}
            ]});
        let it = civitai_item_at(&m, "lora", "anima", now).unwrap();
        assert_eq!(it["paid"]["ends"], "2026-11-13T12:05:58.857Z");
        assert!(it["versions"][1]["paid"].is_null());
    }

    #[test]
    fn civitai_query_and_item() {
        let q = civitai_query("lora", "moss", " cat ", "newest", true, "abc");
        assert!(q.contains(&("types", "LORA".into())) && q.contains(&("types", "DoRA".into())));
        assert!(q.contains(&("baseModels", "MOSS Image".into())) && q.contains(&("baseModels", "MOSS Image Base".into())));
        assert!(q.contains(&("sort", "Newest".into())) && q.contains(&("query", "cat".into())) && q.contains(&("cursor", "abc".into())));
        assert!(!civitai_query("workflow", "anima", "", "", false, "").iter().any(|(k, _)| *k == "baseModels"));
        let m = json!({"id": 77, "name": "Cute", "nsfw": false, "creator": {"username": "u"}, "tags": ["a"], "stats": {"downloadCount": 9, "thumbsUpCount": 3},
            "modelVersions": [
                {"id": 1, "name": "sdxl v1", "baseModel": "SDXL 1.0", "files": [], "images": []},
                {"id": 2, "name": "v2", "baseModel": "Anima", "publishedAt": "2026-10-01T00:00:00Z", "trainedWords": ["cute"],
                 "files": [{"name": "cute.safetensors", "sizeKB": 1024.0, "primary": true, "downloadUrl": "https://civitai.com/api/download/models/2", "hashes": {"SHA256": "ABCD"}}],
                 "images": [{"url": "https://image.civitai.com/x/original=true/a.jpeg", "nsfwLevel": 4}, {"url": "https://image.civitai.com/x/width=800/b.jpeg", "nsfwLevel": 1}, {"url": "https://image.civitai.com/x/v.mp4", "type": "video"}]}
            ]});
        let it = civitai_item(&m, "lora", "anima").unwrap();
        assert_eq!((it["id"].as_str(), it["family"].as_str(), it["usable"].as_bool()), (Some("77"), Some("anima"), Some(true)));
        assert_eq!(it["versions"].as_array().unwrap().len(), 1);
        assert_eq!(it["versions"][0]["files"][0]["sha256"], "abcd");
        assert_eq!(it["size"], 1048576);
        assert_eq!(it["cover"], "https://image.civitai.com/x/width=450/b.jpeg"); // 尺度最低的那張、縮小
        assert_eq!(it["images"], json!([{"url": "https://image.civitai.com/x/width=450/a.jpeg", "nsfw": 4}, {"url": "https://image.civitai.com/x/width=450/b.jpeg", "nsfw": 1},
            {"url":"https://image.civitai.com/x/v.mp4","nsfw":1,"type":"video"}]));
        // 不限底模：兩個版本都在，第一個是 SDXL（2026-11-06 起內建流程畫得了）
        let all = civitai_item(&m, "lora", "").unwrap();
        assert_eq!((all["versions"].as_array().unwrap().len(), all["usable"].as_bool()), (2, Some(true)));
        assert!(civitai_item(&m, "lora", "qwen21").is_none());
    }

    #[test]
    fn modelscope_body_items_files() {
        let b = ms_body("lora", "anima", "girl", 2, 48, "newest", "");
        assert_eq!((b["Name"].as_str(), b["PageNumber"].as_u64(), b["PageSize"].as_u64(), b["SortBy"].as_str()), (Some("anima girl"), Some(2), Some(48), Some("GmtModified")));
        assert_eq!((b["SingleCriterion"][1]["StringValue"].as_str(), b["Criterion"].as_array().map(Vec::len)), (Some("all"), Some(0)));
        // 跟網頁版一樣：大底模 all、子底模 contains（一次好幾個）
        let b = ms_body("model", "qwen21", "", 0, 24, "", "dimension");
        assert_eq!((b["SingleCriterion"][0]["StringValue"].as_str(), b["SingleCriterion"][1]["StringValue"].as_str()), (Some("Checkpoint"), Some("all")));
        assert_eq!(b["Criterion"], json!([
            {"category": "sub_vision_foundation", "predicate": "contains", "values": ["QWEN_IMAGE_2_1", "QWEN_IMAGE_2_1_TURBO"]},
            {"category": "aigc_official_tags", "predicate": "contains", "values": ["dimension"]}]));
        assert_eq!((b["PageNumber"].as_u64(), ms_body("lora", "", "", 1, 500, "", "")["PageSize"].as_u64()), (Some(1), Some(100)));
        // 2026-10-29 實際回應的欄位（節錄）
        let resp = json!({"Code": 200, "Success": true, "Data": {"Model": {"TotalCount": 1966, "Models": [
            {"Path": "Lybobo", "Name": "Qwen-Image-2.1_C200_V2", "ChineseName": "", "AigcType": "LoRA", "VisionFoundation": "QWEN_IMAGE_2_1",
             "TriggerWords": [""], "CoverImages": [], "Downloads": 8, "StorageSize": 2349224366u64, "License": "Apache License 2.0", "Tags": ["LoRA"], "Stars": 4, "Description": ""}]}}});
        let (items, total) = ms_items(&resp, "lora", "qwen21").unwrap();
        assert_eq!(total, 1966);
        let it = &items[0];
        assert_eq!((it["id"].as_str(), it["name"].as_str(), it["family"].as_str()), (Some("Lybobo/Qwen-Image-2.1_C200_V2"), Some("Qwen-Image-2.1_C200_V2"), Some("qwen21")));
        assert_eq!((it["triggers"].as_array().unwrap().len(), it["cover"].is_null(), it["description"].is_null()), (0, true, true));
        assert!(ms_items(&json!({"Code": 10010103009u64, "Success": false, "Message": "登录失败"}), "lora", "").unwrap_err().contains("登录失败"));
        // 子底模才是準的：大底模寫 QWEN_IMAGE_20_B、子底模 QWEN_IMAGE_2_1 的是 Qwen 2.1；子底模 2512 的不是
        let q = json!({"Code": 200, "Success": true, "Data": {"Model": {"TotalCount": 2, "Models": [
            {"Path": "a", "Name": "qh", "VisionFoundation": "QWEN_IMAGE_20_B", "SubVisionFoundation": "QWEN_IMAGE_2_1"},
            {"Path": "b", "Name": "x2512", "VisionFoundation": "QWEN_IMAGE_20_B", "SubVisionFoundation": "QWEN_IMAGE_2512"}]}}});
        let (items, _) = ms_items(&q, "lora", "").unwrap();
        assert_eq!((items[0]["family"].as_str(), items[0]["usable"].as_bool(), items[1]["family"].as_str()), (Some("qwen21"), Some(true), None));
        // Anima 靠關鍵字找：撈到的 Krea 2「anima 風」LoRA 要拿掉，沒有底模標籤的留著
        let mixed = json!({"Code": 200, "Success": true, "Data": {"Model": {"TotalCount": 2, "Models": [
            {"Path": "a", "Name": "krea2-anima", "VisionFoundation": "KREA_2"},
            {"Path": "b", "Name": "anima-style", "VisionFoundation": ""},
            {"Path": "c", "Name": "qwen-2511-anima", "VisionFoundation": ""}]}}});
        let (items, _) = ms_items(&mixed, "lora", "anima").unwrap();
        assert_eq!((items.len(), items[0]["id"].as_str()), (1, Some("b/anima-style")));
        assert_eq!(ms_items(&mixed, "lora", "").unwrap().0.len(), 3);
        let files = json!({"Code": 200, "Success": true, "Data": {"Files": [
            {"Path": "images", "Type": "tree", "Size": 0, "Sha256": ""},
            {"Path": "README.md", "Type": "blob", "Size": 10, "Sha256": "aa"},
            {"Path": "ckpt/step500.safetensors", "Type": "blob", "Size": 100, "Sha256": "BB"},
            {"Path": "我的 lora.safetensors", "Type": "blob", "Size": 300, "Sha256": "cc"}]}});
        let fs = ms_files(&files, "a/b").unwrap();
        assert_eq!(fs.len(), 2);
        assert_eq!((fs[0]["name"].as_str(), fs[0]["sha256"].as_str(), fs[0]["primary"].as_bool()), (Some("step500.safetensors"), Some("bb"), Some(false)));
        assert_eq!(fs[1]["primary"], true);
        assert_eq!(fs[1]["url"], "https://modelscope.cn/models/a/b/resolve/master/%E6%88%91%E7%9A%84%20lora.safetensors");
        assert!(ms_id_ok("Q1131Q/anima-aesthetic-v1.1") && !ms_id_ok("a/../b") && !ms_id_ok("a/b/c") && !ms_id_ok("../x"));
    }

    /// 2026-10-30 魔塔網頁版實際的回應：封面、觸發詞、生圖次數都在 MuseInfo（最外層的 CoverImages、TriggerWords 常常是空的）
    #[test]
    fn modelscope_muse_info() {
        let m = json!({"Path": "bozoyan", "Name": "MOSS-Image-SFT-8-steps-dmd", "ChineseName": "8步MOSS", "VisionFoundation": "MOSS_IMAGE_SFT",
            "TriggerWords": null, "CoverImages": [], "Downloads": 5, "Stars": 0,
            "MuseInfo": {"genImageCount": 20, "model": {"favoriteCount": 3}, "stableDiffusionSubVersion": "MOSS_IMAGE_SFT", "stableDiffusionSubVersionDesc": "MOSS-Image-SFT",
                "versions": [
                    {"coverImages": [{"url": "https://resources.modelscope.cn/cover-images/a.png"}, {"url": "https://resources.modelscope.cn/cover-images/b.gif"}],
                     "modelVersion": {"triggerWords": "[\"moss style\", \"\"]", "versionName": "v2"}},
                    {"coverImages": [{"url": "https://resources.modelscope.cn/cover-images/c.png"}], "modelVersion": {"triggerWords": "[]"}}]}});
        let (items, _) = ms_items(&json!({"Code": 200, "Success": true, "Data": {"Model": {"TotalCount": 1, "Models": [m]}}}), "lora", "moss").unwrap();
        let it = &items[0];
        assert_eq!(it["cover"], "https://resources.modelscope.cn/cover-images/a.png?x-oss-process=image/resize,w_500/format,webp/quality,Q_60");
        assert_eq!(it["images"][1]["url"], "https://resources.modelscope.cn/cover-images/b.gif"); // 動圖不轉 webp
        assert_eq!(it["images"].as_array().unwrap().len(), 3);
        assert_eq!((it["gens"].as_u64(), it["likes"].as_u64()), (Some(20), Some(3)));
        assert_eq!(it["triggers"], json!(["moss style"]));
        assert_eq!(it["base"], "MOSS-Image-SFT");
        // 魔塔沒有 Anima 可選：作者什麼都標（實際看到的例子），標籤不能信。名字或說明寫 anima → 當 Anima（猜的，標出來）；名字明寫別的底模的不算
        let mislabeled = json!({"Code": 200, "Success": true, "Data": {"Model": {"TotalCount": 9, "Models": [
            {"Path": "a", "Name": "Anima_base_v1_character", "VisionFoundation": "SD_1_5", "MuseInfo": {"stableDiffusionSubVersionDesc": "stable-diffusion-v1-5"}},
            {"Path": "b", "Name": "anima-aesthetic-v1.1", "VisionFoundation": "FLUX_2", "SubVisionFoundation": "FLUX2_DEV"},
            {"Path": "c", "Name": "bskff", "VisionFoundation": "SD_XL", "Description": "这选不了Anima基础模型,这是Anima的lora."},
            {"Path": "d", "Name": "anima_ponytail_swan", "VisionFoundation": "Z_IMAGE_TURBO"},
            {"Path": "x", "Name": "Z-image-Anima", "VisionFoundation": "Z_IMAGE_TURBO"},
            {"Path": "x", "Name": "ZIB-anima", "VisionFoundation": "QWEN_IMAGE_20_B"},
            {"Path": "x", "Name": "animaEdit", "ChineseName": "Klein_动漫", "VisionFoundation": "FLUX_2"},
            {"Path": "x", "Name": "wan2.2-anima", "VisionFoundation": "SD_XL"},
            {"Path": "x", "Name": "plain", "VisionFoundation": "SD_XL"}]}}});
        let (items, _) = ms_items(&mislabeled, "lora", "anima").unwrap();
        assert_eq!(items.iter().map(|i| i["id"].as_str().unwrap()).collect::<Vec<_>>(), ["a/Anima_base_v1_character", "b/anima-aesthetic-v1.1", "c/bskff", "d/anima_ponytail_swan"]);
        assert_eq!((items[0]["family"].as_str(), items[0]["family_guess"].as_bool(), items[0]["base"].as_str()), (Some("anima"), Some(true), Some("stable-diffusion-v1-5")));
        // 不是在找 Anima：名字寫 anima 的照樣認，只有說明提到的不算（照作者標的）
        let (items, _) = ms_items(&mislabeled, "lora", "").unwrap();
        assert_eq!((items[1]["family"].as_str(), items[2]["family"].as_str()), (Some("anima"), Some("sdxl")));
        // 分類標籤（網頁版上面那排「二次元、写实摄影…」）
        let b = ms_body("lora", "", "", 1, 24, "", "dimension");
        assert_eq!(b["Criterion"], json!([{"category": "aigc_official_tags", "predicate": "contains", "values": ["dimension"]}]));
        assert_eq!(ms_body("lora", "", "", 1, 24, "", "bad tag!")["Criterion"], json!([]));
    }

    #[test]
    fn modelscope_tags() {
        let v = json!({"Code": 200, "Success": true, "Data": {"data": [
            {"Tag": "woman", "ChineseName": "女生", "TagType": "contentElement", "IsTop": 5, "IsDeleted": 0},
            {"Tag": "dimension", "ChineseName": "二次元", "TagType": "designStyle", "IsTop": 30, "IsDeleted": 0},
            {"Tag": "photography", "ChineseName": "写实摄影", "TagType": "designStyle", "IsTop": 33, "IsDeleted": 0},
            {"Tag": "music-style-pop", "ChineseName": "流行", "TagType": "musicStyle", "IsTop": 1, "IsDeleted": 0},
            {"Tag": "new-thing", "ChineseName": "新东西", "TagType": "modelFunction", "IsTop": 1, "IsDeleted": 0},
            {"Tag": "gone", "ChineseName": "删掉的", "TagType": "designStyle", "IsTop": 99, "IsDeleted": 1}]}});
        let t = ms_tags(&v).unwrap();
        let got: Vec<(&str, &str, &str)> = t.iter().map(|x| (x["tag"].as_str().unwrap(), x["label"].as_str().unwrap(), x["group"].as_str().unwrap())).collect();
        assert_eq!(got, [("photography", "寫實攝影", "風格"), ("dimension", "二次元", "風格"), ("woman", "女生", "內容"), ("new-thing", "新东西", "功能")]);
    }

    #[test]
    fn runninghub_items() {
        let resp = json!({"code": 0, "msg": "success", "data": {"page": {"total": 5, "records": [
            {"id": "2004520621293486081", "name": "【微电影】分镜 Qwen", "description": "单图提供参考", "runCount": "12", "categoryName": "图生图",
             "backgroundUrl": "https://rh-images.xiaoyaoyou.com/a.jpg"},
            {"id": "../x", "name": "壞的"}]}}});
        let (items, total) = rh_items(&resp).unwrap();
        assert_eq!((items.len(), total), (1, 5));
        assert_eq!((items[0]["downloads"].as_u64(), items[0]["url"].as_str()), (Some(12), Some("https://www.runninghub.cn/post/2004520621293486081")));
        assert!(rh_items(&json!({"code": 500, "msg": "busy"})).unwrap_err().contains("busy"));
        assert_eq!(rh_body("qwen", 0)["pageNum"], 1);
    }

    #[test]
    fn lora_search_terms_and_scoring_for_cn_and_en_names() {
        assert_eq!(infer_family_from_model_name("moss_image_sft_int8_convrot.safetensors"), Some("moss"));
        assert_eq!(infer_family_from_model_name("qwen_image_2.1_turbo.safetensors"), Some("qwen21"));
        assert_eq!(infer_family_from_model_name("anima_v1.safetensors"), Some("anima"));

        let t1 = lora_search_terms("加速_16步高画质_cfg1.safetensors");
        assert_eq!(t1[0], "16步高画质");

        let t2 = lora_search_terms("画风_MJ中式美学_触发词MJCN_Style.safetensors");
        assert!(t2.iter().any(|s| s.contains("MJ中式美学")), "{t2:?}");
        assert!(t2.iter().any(|s| s.contains("MJCN")), "{t2:?}");

        let t3 = lora_search_terms("优化_摆脱AI眼神_TheLook.safetensors");
        assert!(t3.iter().any(|s| s == "摆脱AI眼神"), "{t3:?}");
        assert!(t3.iter().any(|s| s == "TheLook"), "{t3:?}");

        let t4 = lora_search_terms("优化_暖阳辉光_Afterlight.safetensors");
        assert!(t4.iter().any(|s| s == "暖阳辉光"), "{t4:?}");
        assert!(t4.iter().any(|s| s == "Afterlight"), "{t4:?}");

        let (s_exact, k_exact) = score_lora_candidate(
            "优化_暖阳辉光_Afterlight.safetensors",
            Some("moss"),
            "暖阳辉光",
            Some("moss"),
            "sub/优化_暖阳辉光_Afterlight.safetensors",
        );
        assert_eq!((s_exact, k_exact), (95, "exact_file"));

        let (s_match, k_match) = score_lora_candidate(
            "优化_暖阳辉光_Afterlight.safetensors",
            Some("moss"),
            "暖阳辉光 Afterlight",
            Some("moss"),
            "afterlight_v1.safetensors",
        );
        let (s_wrong_fam, _) = score_lora_candidate(
            "优化_暖阳辉光_Afterlight.safetensors",
            Some("moss"),
            "暖阳辉光 Afterlight",
            Some("sdxl"),
            "afterlight_v1.safetensors",
        );
        assert_eq!(k_match, "keyword");
        assert!(s_match > s_wrong_fam, "{s_match} vs {s_wrong_fam}");

        // 2027-01-02 實測案例：去家族毒詞（moss/anima）、訓練步數/輪次、黏尾版本號
        let tm = lora_search_terms_for("moss\\moss-masterpieces-moss-timestep.safetensors", Some("moss"));
        assert_eq!(tm, vec!["masterpieces"]);
        let tn = lora_search_terms_for("moss\\nai3_v5_step1495.safetensors", Some("moss"));
        assert_eq!(tn, vec!["nai3"]);
        let tr = lora_search_terms_for("moss\\moss_RBEv2.safetensors", Some("moss"));
        assert_eq!(tr[0], "RBE");
        assert!(tr.iter().any(|s| s == "RBEv2"), "{tr:?}");
        let tk = lora_search_terms_for("moss\\kieed_moss_friend-000020.safetensors", Some("moss"));
        assert_eq!(tk[0], "kieed friend");
        assert!(!tk.iter().any(|s| s.to_lowercase().contains("moss") || s.contains("000020")), "{tk:?}");
        assert_eq!(infer_family_from_lora_path("moss\\target-epoch0150-step000150.safetensors"), Some("moss"));
        assert_eq!(infer_family_from_lora_path("qwen21/foo.safetensors"), Some("qwen21"));
        assert_eq!(lora_compact_stem("moss\\Nyte_tyde-Moss.safetensors"), "nytetydemoss");
        // 連字號與底線不同仍算精確檔名（94 分）
        let (sc_comp, mk_comp) = score_lora_candidate("foo_bar_baz.safetensors", Some("moss"), "Title", Some("moss"), "foo-bar-baz.safetensors");
        assert_eq!((sc_comp, mk_comp), (94, "exact_file"));
    }
}
