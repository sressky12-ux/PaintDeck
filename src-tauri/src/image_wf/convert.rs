//! 內建流程匯出標記與 API 格式轉 ComfyUI 畫布格式。

use super::*;
use super::analyze::is_num;
use super::build::{int_of, str_of};

// ---------------------------------------------------------------- 內建功能匯出：加標記
pub(super) fn set_title(n: &mut Value, mark: &str) {
    if !n["_meta"].is_object() {
        n["_meta"] = json!({});
    }
    let old = n["_meta"]["title"].as_str().unwrap_or("").to_string();
    if old.contains(mark) {
        return;
    }
    n["_meta"]["title"] = json!(if old.is_empty() { mark.to_string() } else { format!("{old} {mark}") });
}

/// graphs::build 組出來的內建流程 → 加上槽位標記的 API 格式工作流（匯出給使用者在 ComfyUI 改，改好再匯入取代）。
/// 比對用 p.prompt_resolved／p.negative_resolved（{a|b} 已展開的），沒有就用 p.prompt／p.negative：
/// 文字欄位換成 {{prompt}}／{{negative}}；Load Image 標 {{image}}、{{mask}}、{{refN}}；Anima 多圖參考的 SnapRefSimple 標 {{snapref}}；載入主模型的標 {{model}}；
/// 步數跟生成頁一樣的取樣節點標 {{sampler}}（原本的 _meta 保留）
pub fn mark_for_export(graph: &Nodes, p: &Value) -> Value {
    let mut g = graph.clone();
    let text_of = |resolved: &str, plain: &str| {
        str_of(p.get(resolved)).or_else(|| str_of(p.get(plain))).map(str::to_string)
    };
    let (prompt, negative) = (text_of("prompt_resolved", "prompt"), text_of("negative_resolved", "negative"));
    let init = str_of(p.get("init_image"));
    let mask = str_of(p.get("mask"));
    let model = str_of(p.get("model"));
    let steps = int_of(p.get("steps"));
    let mode = str_of(p.get("mode")).unwrap_or("txt2img");
    let family = str_of(p.get("family"));
    let snapref = mode == "multiref" && family == Some("anima");
    let refs: Vec<&str> = p
        .get("refs")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|r| str_of(r.get("image")))
        .take(16)
        .collect();
    let (mut init_done, mut mask_done) = (false, false);
    let mut ref_done = vec![false; refs.len()];
    for id in sorted_ids(&g) {
        let cls = class(g.get(&id)).to_string();
        let keys: Vec<String> = g[&id]["inputs"].as_object().map(|i| i.keys().cloned().collect()).unwrap_or_default();
        let mut marks: Vec<String> = vec![];
        if (snapref && cls == SNAPREF_CLASS) || (mode == "multiref" && cls == "SnapRefMoss") {
            marks.push(SNAPREF.into());
        }
        for k in keys {
            let Some(s) = g[&id]["inputs"][&k].as_str().map(str::to_string) else { continue };
            let mark = if matches!(k.as_str(), "text" | "prompt" | "negative_prompt") && !s.is_empty() {
                if prompt.as_deref() == Some(s.as_str()) {
                    Some("{{prompt}}")
                } else if negative.as_deref() == Some(s.as_str()) {
                    Some(NEGATIVE)
                } else {
                    None
                }
            } else {
                None
            };
            if let Some(mark) = mark {
                set(&mut g, &id, &k, json!(mark));
            }
            if MODEL_KEYS.contains(&k.as_str()) && k != "model_name" && model == Some(s.as_str()) {
                marks.push(MODEL.into());
            }
            if k == "image" && cls == "LoadImage" {
                if init == Some(s.as_str()) && !init_done {
                    init_done = true;
                    marks.push(IMAGE.into());
                } else if let Some(i) = (0..refs.len()).find(|i| !ref_done[*i] && refs[*i] == s) {
                    ref_done[i] = true;
                    marks.push(format!("{{{{ref{}}}}}", i + 1));
                }
            }
            if k == "image" && cls == "LoadImageMask" && mask == Some(s.as_str()) && !mask_done {
                mask_done = true;
                marks.push(MASK.into());
            }
        }
        if let (Some(want), true, true) = (steps, is_num(&g, &id, "steps"), is_num(&g, &id, "cfg")) {
            if input(&g, &id, "steps").and_then(Value::as_i64) == Some(want) {
                marks.push(SAMPLER.into());
            }
        }
        if let Some(n) = g.get_mut(&id) {
            for mark in marks {
                set_title(n, &mark);
            }
        }
    }
    // 記下是哪個模式、哪個家族匯出的（匯入時自動判斷模式；放大這類沒有主模型的流程靠家族標記才知道要取代誰）
    if MODES.contains(&mode) {
        if let Some(id) = sorted_ids(&g).into_iter().find(|id| class(g.get(id)) == "SaveImage") {
            if let Some(n) = g.get_mut(&id) {
                set_title(n, &format!("{{{{mode:{mode}}}}}"));
                if let Some(f) = family.filter(|f| family_ok(f)) {
                    set_title(n, &format!("{{{{family:{f}}}}}"));
                }
            }
        }
    }
    Value::Object(g)
}

// ---------------------------------------------------------------- API 格式 → ComfyUI 畫布（UI）格式
// 欄位判讀（哪些是畫在節點上的欄位、哪些要多一格「生成後控制」、上傳按鈕…）跟匯入共用 wf_import 的那一份，
// 來回轉換的順序和判斷才不會兩邊各寫一套、改一邊忘了另一邊
use crate::wf_import::{specs as ui_specs, Spec as UiInputSpec};

/// 依動態輸入名稱排序（例如 images.image_1、images.image_2、…、images.image_10 照尾端數字排）
pub(super) fn autogrow_sort_key(k: &str) -> (String, u64, String) {
    let digits = k.rsplit_once('_').and_then(|(head, tail)| tail.parse::<u64>().ok().map(|n| (head.to_string(), n)));
    match digits {
        Some((head, n)) => (head, n, k.to_string()),
        None => (k.to_string(), u64::MAX, k.to_string()),
    }
}

/// 計算每個節點的拓撲深度（沒上游＝第 0 欄；有上游＝上游最大深度 + 1），防環
pub(super) fn node_depths(g: &Nodes, api_ids: &[String]) -> HashMap<String, usize> {
    let mut deps: HashMap<&str, Vec<&str>> = HashMap::new();
    for id in api_ids {
        let mut up = vec![];
        for v in g[id]["inputs"].as_object().into_iter().flatten().map(|(_, v)| v) {
            if is_link(v) {
                if let Some(from) = v[0].as_str().filter(|f| *f != id.as_str() && g.contains_key(*f)) {
                    if !up.contains(&from) {
                        up.push(from);
                    }
                }
            }
        }
        deps.insert(id.as_str(), up);
    }
    fn dfs<'a>(id: &'a str, deps: &HashMap<&'a str, Vec<&'a str>>, memo: &mut HashMap<&'a str, usize>, visiting: &mut HashSet<&'a str>) -> usize {
        if let Some(&d) = memo.get(id) {
            return d;
        }
        if !visiting.insert(id) {
            return 0;
        }
        let d = deps
            .get(id)
            .into_iter()
            .flatten()
            .map(|u| dfs(u, deps, memo, visiting) + 1)
            .max()
            .unwrap_or(0);
        visiting.remove(id);
        memo.insert(id, d);
        d
    }
    let (mut memo, mut visiting) = (HashMap::new(), HashSet::new());
    for id in api_ids {
        dfs(id.as_str(), &deps, &mut memo, &mut visiting);
    }
    memo.into_iter().map(|(k, v)| (k.to_string(), v)).collect()
}

/// ComfyUI API 格式節點圖 → 畫布（UI）格式工作流 JSON（可直接放進 ComfyUI 的 workflows 資料夾開啟，也能被 wf_import 轉回 API）。
/// `object_info` 是 ComfyUI `GET /object_info` 的完整回應（用來決定 widgets_values 順序、seed 控制格與輸出型別）。
pub fn api_to_ui(graph: &Value, object_info: &Value) -> R<Value> {
    let Some(g) = graph.as_object().filter(|m| !m.is_empty()) else {
        return Err("節點圖是空的或格式不對".into());
    };
    let Some(oi) = object_info.as_object().filter(|m| !m.is_empty()) else {
        return Err("缺少 ComfyUI 的節點清單（object_info）".into());
    };
    let api_ids = sorted_ids(g);

    // 1. 節點編號對應：原本是正整數就沿用，非數字（或重複數字如 "01"）就依序重新編號
    let mut id_map: HashMap<String, u64> = HashMap::new();
    let mut used_ids: HashSet<u64> = HashSet::new();
    let mut max_id: u64 = 0;
    for k in &api_ids {
        if let Ok(n) = k.parse::<u64>() {
            if n > 0 && used_ids.insert(n) {
                id_map.insert(k.clone(), n);
                max_id = max_id.max(n);
            }
        }
    }
    for k in &api_ids {
        if !id_map.contains_key(k) {
            max_id += 1;
            while !used_ids.insert(max_id) {
                max_id += 1;
            }
            id_map.insert(k.clone(), max_id);
        }
    }
    let last_node_id = max_id;

    // 查來源節點第 slot 個輸出的型別
    let source_out_type = |from_api_id: &str, slot: usize| -> Option<String> {
        let cls = g.get(from_api_id)?.get("class_type")?.as_str()?;
        oi.get(cls)?
            .get("output")?
            .as_array()?
            .get(slot)?
            .as_str()
            .filter(|t| !t.is_empty())
            .map(str::to_string)
    };

    // 2. 第一趟：建所有連線、各節點的 inputs 與 widgets_values，順便估計尺寸
    let mut next_link_id: u64 = 1;
    let mut links: Vec<Value> = vec![];
    let mut out_links: HashMap<(u64, usize), Vec<u64>> = HashMap::new();
    let mut per_node_inputs: HashMap<String, Vec<Value>> = HashMap::new();
    let mut per_node_widgets: HashMap<String, Vec<Value>> = HashMap::new();
    let mut per_node_size_hint: HashMap<String, (bool, usize)> = HashMap::new(); // (has_multiline, widget_height)

    for api_id in &api_ids {
        let to_ui_id = id_map[api_id];
        let cls = g[api_id]["class_type"].as_str().unwrap_or("");
        let api_inputs = g[api_id]["inputs"].as_object();
        let info = oi.get(cls);
        let specs = info.map(ui_specs).unwrap_or_default();

        let mut node_inputs: Vec<Value> = vec![];
        let mut handled_links: HashSet<String> = HashSet::new();

        let mut push_link = |name: &str, v: &Value, spec_type: Option<&str>, widget_name: Option<&str>| {
            if !handled_links.insert(name.to_string()) {
                return;
            }
            let (Some(from_key), Some(from_slot)) = (v.get(0).and_then(Value::as_str), v.get(1).and_then(Value::as_u64)) else {
                return;
            };
            let Some(&from_ui_id) = id_map.get(from_key) else {
                return;
            };
            let out_ty = source_out_type(from_key, from_slot as usize);
            let link_ty = out_ty
                .as_deref()
                .filter(|t| *t != "*")
                .or_else(|| spec_type.filter(|t| !t.is_empty() && *t != "*"))
                .unwrap_or("*")
                .to_string();
            let input_ty = spec_type.filter(|t| !t.is_empty() && *t != "*").unwrap_or(&link_ty).to_string();
            let to_slot = node_inputs.len();
            let lid = next_link_id;
            next_link_id += 1;
            links.push(json!([lid, from_ui_id, from_slot, to_ui_id, to_slot, link_ty]));
            out_links.entry((from_ui_id, from_slot as usize)).or_default().push(lid);
            let mut inp = Map::new();
            inp.insert("name".into(), json!(name));
            inp.insert("type".into(), json!(input_ty));
            if let Some(wn) = widget_name {
                inp.insert("widget".into(), json!({"name": wn}));
            }
            inp.insert("link".into(), json!(lid));
            node_inputs.push(Value::Object(inp));
        };

        // 照 object_info 順序建立有連線的輸入（含 COMFY_AUTOGROW_V3 的動態欄位，例如 images.image_1）
        for s in &specs {
            if let Some(v) = api_inputs.and_then(|m| m.get(s.name)).filter(|v| is_link(v)) {
                let widget_name = s.is_widget().then_some(s.name);
                push_link(s.name, v, Some(s.slot_type()), widget_name);
            } else if s.type_name().starts_with("COMFY_AUTOGROW") {
                let prefix = format!("{}.", s.name);
                let mut dyn_keys: Vec<&String> = api_inputs
                    .into_iter()
                    .flatten()
                    .filter(|(k, v)| k.starts_with(&prefix) && is_link(v))
                    .map(|(k, _)| k)
                    .collect();
                dyn_keys.sort_by_key(|k| autogrow_sort_key(k));
                for k in dyn_keys {
                    if let Some(v) = api_inputs.and_then(|m| m.get(k)) {
                        push_link(k, v, None, None);
                    }
                }
            }
        }
        // 其餘不在 specs 裡的連線輸入（未知節點或動態輸入）
        for (k, v) in api_inputs.into_iter().flatten() {
            if is_link(v) {
                push_link(k, v, None, None);
            }
        }

        // 照 object_info 的 required → 上傳鈕 → optional 順序排 widgets_values
        let mut widgets: Vec<Value> = vec![];
        let mut widget_h: usize = 0;
        let has_multiline = specs.iter().any(|s| s.is_widget() && s.is_multiline());
        if info.is_some() {
            let push_widget = |s: &UiInputSpec<'_>, val: Value, widgets: &mut Vec<Value>, widget_h: &mut usize| {
                widgets.push(val);
                *widget_h += if s.is_multiline() { 100 } else { 26 };
                if s.has_control() {
                    widgets.push(json!("fixed"));
                    *widget_h += 26;
                }
            };
            for s in specs.iter().filter(|s| s.required && s.is_widget()) {
                let val = match api_inputs.and_then(|m| m.get(s.name)) {
                    Some(v) if !is_link(v) => v.clone(),
                    _ => s.opt("default").cloned().unwrap_or(Value::Null),
                };
                push_widget(s, val, &mut widgets, &mut widget_h);
            }
            if let Some(kind) = specs.iter().filter(|s| s.required).find_map(UiInputSpec::upload_kind) {
                widgets.push(json!(kind));
                widget_h += 26;
            }
            let opt_widgets: Vec<&UiInputSpec<'_>> = specs.iter().filter(|s| !s.required && s.is_widget()).collect();
            if let Some(last) = opt_widgets.iter().rposition(|s| api_inputs.is_some_and(|m| m.contains_key(s.name))) {
                for s in &opt_widgets[..=last] {
                    // 沒提供的選填欄位放 null（前端保留預設、wf_import 匯回時也不會多塞原本沒有的欄位）
                    let val = match api_inputs.and_then(|m| m.get(s.name)) {
                        Some(v) if !is_link(v) => v.clone(),
                        _ => Value::Null,
                    };
                    push_widget(s, val, &mut widgets, &mut widget_h);
                }
            }
        } else {
            // object_info 裡沒有這個節點時的退路：非連線輸入照原順序放進去
            for (k, v) in api_inputs.into_iter().flatten() {
                if !is_link(v) {
                    widgets.push(v.clone());
                    widget_h += 26;
                    if (v.is_i64() || v.is_u64()) && matches!(k.as_str(), "seed" | "noise_seed") {
                        widgets.push(json!("fixed"));
                        widget_h += 26;
                    }
                }
            }
        }

        per_node_inputs.insert(api_id.clone(), node_inputs);
        per_node_widgets.insert(api_id.clone(), widgets);
        per_node_size_hint.insert(api_id.clone(), (has_multiline, widget_h));
    }

    // 3. 依拓撲深度分欄、算執行順序與不重疊的座標
    let depths = node_depths(g, &api_ids);
    let mut columns: BTreeMap<usize, Vec<String>> = BTreeMap::new();
    for id in &api_ids {
        columns.entry(depths.get(id).copied().unwrap_or(0)).or_default().push(id.clone());
    }

    // 先組好每個節點的 outputs 並算出最終寬高
    let mut per_node_outputs: HashMap<String, Vec<Value>> = HashMap::new();
    let mut per_node_size: HashMap<String, [usize; 2]> = HashMap::new();
    for api_id in &api_ids {
        let ui_id = id_map[api_id];
        let cls = g[api_id]["class_type"].as_str().unwrap_or("");
        let info = oi.get(cls);
        let out_types: Vec<String> = info
            .and_then(|i| i["output"].as_array())
            .into_iter()
            .flatten()
            .map(|v| v.as_str().filter(|t| !t.is_empty()).unwrap_or("*").to_string())
            .collect();
        let out_names: Vec<String> = info
            .and_then(|i| i["output_name"].as_array())
            .into_iter()
            .flatten()
            .map(|v| v.as_str().unwrap_or("").to_string())
            .collect();
        let max_used = out_links.keys().filter(|(nid, _)| *nid == ui_id).map(|(_, slot)| slot + 1).max().unwrap_or(0);
        let out_count = out_types.len().max(max_used);
        let mut node_outputs = Vec::with_capacity(out_count);
        for slot in 0..out_count {
            let ty = out_types.get(slot).map(String::as_str).unwrap_or("*");
            let name = out_names.get(slot).map(String::as_str).filter(|s| !s.is_empty()).unwrap_or(ty);
            let slot_links = out_links.remove(&(ui_id, slot)).unwrap_or_default();
            node_outputs.push(json!({"name": name, "type": ty, "links": slot_links, "slot_index": slot}));
        }
        let (has_multiline, widget_h) = per_node_size_hint[api_id];
        let w = if has_multiline {
            360
        } else if per_node_widgets[api_id].is_empty() {
            220
        } else {
            300
        };
        let sockets = per_node_inputs[api_id].len().max(node_outputs.len());
        let h = (54 + sockets * 20 + widget_h).max(60);
        per_node_outputs.insert(api_id.clone(), node_outputs);
        per_node_size.insert(api_id.clone(), [w, h]);
    }

    let mut pos_map: HashMap<String, [usize; 2]> = HashMap::new();
    let mut order_map: HashMap<String, usize> = HashMap::new();
    let mut next_order: usize = 0;
    for (col, ids) in &columns {
        let x = 40 + col * 400;
        let mut y = 40usize;
        for id in ids {
            let [_, h] = per_node_size[id];
            pos_map.insert(id.clone(), [x, y]);
            order_map.insert(id.clone(), next_order);
            next_order += 1;
            y += h + 60;
        }
    }

    // 4. 組裝節點清單（照節點編號排，order 記錄拓撲順序）
    let mut ui_nodes: Vec<Value> = Vec::with_capacity(api_ids.len());
    for api_id in &api_ids {
        let ui_id = id_map[api_id];
        let cls = g[api_id]["class_type"].as_str().unwrap_or("");
        let mut node = Map::new();
        node.insert("id".into(), json!(ui_id));
        node.insert("type".into(), json!(cls));
        if let Some(t) = g[api_id]["_meta"]["title"].as_str().filter(|t| !t.is_empty()) {
            node.insert("title".into(), json!(t));
        }
        node.insert("pos".into(), json!(pos_map[api_id]));
        node.insert("size".into(), json!(per_node_size[api_id]));
        node.insert("flags".into(), json!({}));
        node.insert("order".into(), json!(order_map[api_id]));
        node.insert("mode".into(), json!(0));
        node.insert("inputs".into(), Value::Array(per_node_inputs.remove(api_id).unwrap_or_default()));
        node.insert("outputs".into(), Value::Array(per_node_outputs.remove(api_id).unwrap_or_default()));
        node.insert("properties".into(), json!({"Node name for S&R": cls}));
        node.insert("widgets_values".into(), Value::Array(per_node_widgets.remove(api_id).unwrap_or_default()));
        ui_nodes.push(Value::Object(node));
    }

    Ok(json!({
        "last_node_id": last_node_id,
        "last_link_id": next_link_id - 1,
        "nodes": ui_nodes,
        "links": links,
        "groups": [],
        "config": {},
        "extra": {},
        "version": 0.4,
    }))
}

/// 家族代號：英數和底線（跟 feature_flows 的鍵一樣），other／custom 不算
pub(super) fn family_ok(f: &str) -> bool {
    !f.is_empty() && f != crate::families::OTHER && f != "custom" && f.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// 匯出時寫在 Save Image 標題的 {{mode:<模式>}}（mark_for_export）；照節點編號找第一個
pub fn mode_mark(graph: &Value) -> Option<&'static str> {
    let g = graph.as_object()?;
    sorted_ids(g).into_iter().find_map(|id| {
        let t = title(g.get(&id));
        MODES.into_iter().find(|m| t.contains(&format!("{{{{mode:{m}}}}}")))
    })
}

/// 同上的 {{family:<家族>}}
pub fn family_mark(graph: &Value) -> Option<String> {
    let g = graph.as_object()?;
    sorted_ids(g).into_iter().find_map(|id| {
        let t = title(g.get(&id));
        let rest = &t[t.find("{{family:")? + "{{family:".len()..];
        let f = &rest[..rest.find("}}")?];
        family_ok(f).then(|| f.to_string())
    })
}

/// 匯出內建流程時還沒放圖：用佔位圖代替（放在 ComfyUI 的 input，檔名固定、已經有就不重寫），
/// 使用者到 ComfyUI 再換成要的圖。回傳補了哪些（"image"、"mask"、"ref"），給畫面提示
pub fn export_placeholders(p: &mut Map<String, Value>, input: &Path) -> R<Vec<&'static str>> {
    let mode = str_of(p.get("mode")).unwrap_or("txt2img").to_string();
    let mut filled = vec![];
    // 先寫暫存檔再改名：寫到一半中斷也不會留下壞檔（檔名固定，有檔就不重寫）
    let write = |f: &Path, img: image::GrayImage| -> Result<(), String> {
        std::fs::create_dir_all(input).map_err(|e| format!("建不了 ComfyUI 的 input 資料夾：{e}"))?;
        let tmp = f.with_extension("png.part");
        img.save_with_format(&tmp, image::ImageFormat::Png).map_err(|e| e.to_string())?;
        std::fs::rename(&tmp, f).map_err(|e| e.to_string())
    };
    let gray = |name: &str| -> R<String> {
        let f = input.join(name);
        if !f.is_file() {
            write(&f, image::GrayImage::from_pixel(1024, 1024, image::Luma([128]))).map_err(|e| format!("寫不了佔位圖：{e}"))?;
        }
        Ok(name.to_string())
    };
    if matches!(mode.as_str(), "img2img" | "inpaint" | "upscale") && str_of(p.get("init_image")).is_none() {
        p.insert("init_image".into(), json!(gray(EXPORT_PLACEHOLDER)?));
        filled.push("image");
    }
    if mode == "inpaint" && str_of(p.get("mask")).is_none() {
        // 遮罩跟輸入圖一樣大：中間一塊（寬高各一半）是白的
        let init = str_of(p.get("init_image")).unwrap_or(EXPORT_PLACEHOLDER).to_string();
        let f = input.join(&init);
        if !f.is_file() {
            // 跟 api_gen 的 build_error 一樣的說法
            return Err(format!("找不到輸入圖片：{init}。解法：重新放一次圖片（上傳暫存可能被清掉了）。"));
        }
        let (w, h) = image::image_dimensions(&f).map_err(|e| format!("讀不到輸入圖的大小：{e}"))?;
        let name = format!("anima_export_mask_{w}x{h}.png");
        let f = input.join(&name);
        if !f.is_file() {
            // 灰階（一個像素一個位元組）：ComfyUI 的 Load Image (as Mask) 會轉成 RGBA，紅色通道就是這個值
            let (x0, x1, y0, y1) = (w / 4, w - w / 4, h / 4, h - h / 4);
            let m = image::GrayImage::from_fn(w, h, |x, y| image::Luma([if (x0..x1).contains(&x) && (y0..y1).contains(&y) { 255 } else { 0 }]));
            write(&f, m).map_err(|e| format!("寫不了佔位遮罩：{e}"))?;
        }
        p.insert("mask".into(), json!(name));
        filled.push("mask");
    }
    let has_ref = p.get("refs").and_then(Value::as_array).is_some_and(|a| a.iter().any(|r| str_of(r.get("image")).is_some()));
    if mode == "multiref" && !has_ref {
        p.insert("refs".into(), json!([{"image": gray(EXPORT_PLACEHOLDER)?}]));
        filled.push("ref");
    }
    Ok(filled)
}
