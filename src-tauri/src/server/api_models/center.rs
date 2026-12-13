//! Inventory actions resolve opaque snapshots again, never paths supplied by the browser.
use super::*;
use crate::{cache, setup};
use sha2::{Digest, Sha256};
use std::{collections::HashSet, fs, io, time::UNIX_EPOCH};

type Roots = HashMap<PathBuf, (String, bool)>;

fn roots(comfy: &Path) -> Roots {
    let mut roots = Roots::new();
    for (kind, _) in model_dirs::KINDS {
        for (p, external) in model_dirs::kind_roots(comfy, kind) {
            if let Ok(root) = p.canonicalize() {
                if !external || !roots.contains_key(&root) {
                    roots.insert(root, (kind.to_string(), external));
                }
            }
        }
    }
    for kind in ["snapref_moss", "moss_encoder_adapters"] {
        if let Ok(root) = comfy.join("models").join(kind).canonicalize() {
            roots.entry(root).or_insert((kind.to_owned(), false));
        }
    }
    roots
}

fn stamp(path: &Path) -> io::Result<(String, u64, u64)> {
    let meta = fs::symlink_metadata(path)?;
    if !meta.is_file() || cache::linked(&meta) {
        return Err(io::Error::other("不處理連結"));
    }
    let modified = meta
        .modified()?
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    let key = format!("{:?}:{}:{}", path, meta.len(), modified.as_nanos());
    Ok((
        format!("{:x}", Sha256::digest(key)),
        meta.len(),
        modified.as_secs(),
    ))
}

fn walk(dir: &Path, paths: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if cache::linked(&meta) {
            continue;
        }
        if meta.is_dir() {
            walk(&path, paths)
        } else if meta.is_file() && model_dirs::is_model_file(&path) {
            paths.push(path)
        }
    }
}

fn valid_name(name: &str) -> bool {
    !name.contains(['\\', ':', '\0'])
        && !name.split('/').any(|n| matches!(n, "" | "." | ".."))
        && model_dirs::is_model_file(Path::new(name))
}

fn active_names(app: &Shared) -> Result<HashSet<String>, ApiError> {
    fn collect(v: &Value, set: &mut HashSet<String>) {
        match v {
            Value::String(s) => {
                let name = s.replace('\\', "/").to_lowercase();
                if model_dirs::is_model_file(Path::new(&name)) {
                    set.insert(name.rsplit('/').next().unwrap_or("").into());
                }
            }
            Value::Array(a) => {
                for x in a {
                    collect(x, set)
                }
            }
            Value::Object(a) => {
                for x in a.values() {
                    collect(x, set)
                }
            }
            _ => {}
        }
    }
    let mut names = HashSet::new();
    for id in app.db.open_jobs()? {
        if let Some(row) = app.db.job(&id)? {
            for v in row.values() {
                collect(v, &mut names)
            }
        }
    }
    Ok(names)
}

fn scan(roots: &Roots, trash: &Path, details: bool) -> Vec<(PathBuf, Value)> {
    let mut files = Vec::new();
    let mut seen = HashSet::new();
    let mut ordered: Vec<_> = roots.iter().collect();
    ordered.sort_by_key(|(p, (_, external))| (*external, (*p).clone()));
    for (root, (kind, external)) in ordered {
        let mut paths = vec![];
        walk(root, &mut paths);
        for p in paths {
            if p.starts_with(trash) || !seen.insert(p.clone()) {
                continue;
            }
            let Ok((id, size, modified)) = stamp(&p) else {
                continue;
            };
            let Some(name) = p
                .strip_prefix(root)
                .ok()
                .and_then(Path::to_str)
                .map(|s| s.replace('\\', "/"))
            else {
                continue;
            };
            if !valid_name(&name) {
                continue;
            }
            let mut row = json!({"label":model_dirs::kind_label(kind),"id":id,"root":root,"name":name,"kind":kind,"external":external,"size":size,"modified":modified});
            if details {
                if matches!(kind.as_str(), "diffusion_models" | "checkpoints" | "loras") {
                    row["family"] = json!(families::detect(&p));
                }
                if let Some(pic) = cover(&p) {
                    row["preview"] = json!(format!("/api/models/center/preview?id={id}"));
                    row["video"] = json!(crate::lora_cover::media::is_clip(
                        &pic.to_string_lossy(),
                        ""
                    ));
                }
            }
            files.push((p, row));
        }
    }
    files
}

fn cover(path: &Path) -> Option<PathBuf> {
    let parent = path.parent()?;
    let pic = super::super::api_misc::local_lora_preview(
        &[parent.to_owned()],
        path.file_name()?.to_str()?,
    )?;
    cache::safe_path(parent, &pic).then_some(pic)
}

fn trash_dir(app: &Shared) -> PathBuf {
    app.paths.root.join("待刪除").join("模型管理")
}

fn valid_bin(bin: &Path) -> bool {
    bin.parent()
        .and_then(Path::parent)
        .is_some_and(|root| cache::safe_path(root, bin))
}

fn removed(bin: &Path, roots: &Roots) -> Vec<(PathBuf, Value)> {
    let mut items = vec![];
    if !valid_bin(bin) {
        return items;
    }
    let Ok(entries) = fs::read_dir(bin) else {
        return items;
    };
    for entry in entries.flatten() {
        let folder = entry.path();
        let note = folder.join("original.json");
        let src = folder.join("model.bin");
        if !cache::safe_path(bin, &note) || !cache::safe_path(bin, &src) {
            continue;
        }
        let Some(mut row) = fs::read(&note)
            .ok()
            .and_then(|data| serde_json::from_slice::<Value>(&data).ok())
        else {
            continue;
        };
        let (Some(root), Some(name)) = (row["root"].as_str(), row["name"].as_str()) else {
            continue;
        };
        if !valid_name(name) {
            continue;
        }
        let Ok((id, size, modified)) = stamp(&src) else {
            continue;
        };
        if row["size"] != size {
            continue;
        }
        row["offline"] = json!(!roots.contains_key(Path::new(root)));
        row["id"] = json!(id);
        row["modified"] = json!(modified);
        row["removed"] = json!(true);
        items.push((src, row));
    }
    items
}

pub async fn catalog(State(app): State<Shared>) -> ApiResult {
    let result=blocking(move || {
        let roots=roots(&app.paths.comfy_root);
        let bin=trash_dir(&app);
        let active=active_names(&app)?;
        let manifest=setup::manifest_wants(&app.paths.res);
        let meta=app.db.lora_meta()?;
        let mut rows=vec![];
        for (path,mut row) in scan(&roots,&bin,true){
            let name=row["name"].as_str().unwrap_or_default().to_owned();
            let file=path.file_name().unwrap_or_default().to_string_lossy().to_lowercase();
            let rel=format!("{}/{}",row["kind"].as_str().unwrap_or_default(),name);
            if manifest.iter().any(|m|m.rel.eq_ignore_ascii_case(&rel)) {
                row["listed"]=json!(true);
                let pack=setup::pack_of(&rel);
                row["pack"]=json!(setup::PACKS.iter().find(|p|p.0==pack).map(|p|p.1).unwrap_or(pack));
            }
            row["active"]=json!(active.contains(&file));
            if row["kind"]=="loras" && row["external"]==false {
                if let Some(m)=meta.get(&name).or_else(||meta.get(&name.replace('/',"\\"))){
                    row["versionName"]=m["version"].clone();
                    if let Some(pic)=m["preview"].as_str().filter(|s| row["preview"].is_null() && !s.contains(['/', '\\',':']) && !s.is_empty()){
                        row["preview"]=json!(format!("/lora_preview/{pic}"));
                        row["video"]=json!(crate::lora_cover::media::is_clip(pic,""));
                    }
                }
            }
            rows.push(row);
        }
        rows.extend(removed(&bin,&roots).into_iter().map(|(_,v)|v));
        Ok::<Value,ApiError>(json!({"files":rows,"trash":bin,"busy":app.comfy.live().queue_remaining>0 || !app.db.open_jobs()?.is_empty()}))
    }).await?;
    ok(result)
}

pub async fn preview(
    State(app): State<Shared>,
    Query(q): Query<HashMap<String, String>>,
    req: axum::extract::Request,
) -> ApiResult {
    let id = q.get("id").ok_or_else(|| bad("缺少預覽編號"))?.clone();
    let name = q
        .get("name")
        .filter(|n| valid_name(n))
        .ok_or_else(|| bad("缺少檔名"))?
        .clone();
    let pic = blocking(move || {
        roots(&app.paths.comfy_root).keys().find_map(|root| {
            let p = root.join(&name);
            if !cache::safe_path(root, &p) || stamp(&p).ok()?.0 != id {
                return None;
            }
            cover(&p)
        })
    })
    .await
    .ok_or_else(|| not_found("找不到預覽"))?;
    super::super::api_misc::serve_preview(pic, req).await
}

fn transfer(src: &Path, dest: &Path) -> io::Result<()> {
    // Hard-link then unlink is atomic at destination and never replaces an existing file.
    // A different volume needs a verified copy before the source can be retired.
    match fs::hard_link(src, dest) {
        Ok(()) => {}
        Err(e)
            if e.kind() == io::ErrorKind::CrossesDevices
                || e.kind() == io::ErrorKind::Unsupported =>
        {
            let mut reader = fs::File::open(src)?;
            let mut writer = fs::File::create_new(dest)?;
            let copy = io::copy(&mut reader, &mut writer).and_then(|_| writer.sync_all());
            drop(writer);
            if let Err(e) = copy.and_then(|_| {
                if setup::sha256_file(src)? == setup::sha256_file(dest)? {
                    Ok(())
                } else {
                    Err(io::Error::other("複製校驗失敗"))
                }
            }) {
                let _ = fs::remove_file(dest);
                return Err(e);
            }
        }
        Err(e) => return Err(e),
    }
    if let Err(e) = fs::remove_file(src) {
        let _ = fs::remove_file(dest);
        return Err(e);
    }
    Ok(())
}

fn apply(action: &str, bin: &Path, src: &Path, row: &Value, roots: &Roots) -> Result<(), String> {
    let root = Path::new(row["root"].as_str().ok_or("缺少來源")?);
    let name = row["name"].as_str().ok_or("缺少檔名")?;
    let removed = row["removed"] == true;
    let id = row["id"].as_str().ok_or("缺少編號")?;
    if !valid_name(name) || stamp(src).map_err(|e| e.to_string())?.0 != id {
        return Err("檔案已變動".into());
    }
    if removed {
        if !valid_bin(bin) || !cache::safe_path(bin, src) {
            return Err("待刪除路徑無效".into());
        }
    } else if !roots.contains_key(root) || !cache::safe_path(root, src) || root.join(name) != src {
        return Err("模型來源已改變".into());
    }
    let err = |e: io::Error| e.to_string();
    match action {
        "trash" if !removed => {
            let base = bin.parent().unwrap();
            if !base.exists() {
                fs::create_dir(base).map_err(err)?;
            }
            if !cache::safe_path(base.parent().unwrap(), base) {
                return Err("待刪除資料夾不能是連結".into());
            }
            if !bin.exists() {
                fs::create_dir(bin).map_err(err)?;
            }
            if !valid_bin(bin) {
                return Err("待刪除資料夾不安全".into());
            }
            let folder = bin.join(format!("{}-{id}", chrono::Utc::now().timestamp_micros()));
            fs::create_dir(&folder).map_err(err)?;
            let note = folder.join("original.json");
            let result = fs::write(&note, row.to_string())
                .and_then(|_| transfer(src, &folder.join("model.bin")));
            if result.is_err() {
                let _ = fs::remove_file(note);
                let _ = fs::remove_dir(folder);
            }
            result.map_err(err)?;
        }
        "restore" if removed => {
            let target = root.join(name);
            if !roots.contains_key(root) || !cache::safe_path(root, target.parent().unwrap()) {
                return Err("原資料夾未連線、已移除或路徑不安全".into());
            }
            if target.try_exists().map_err(err)? {
                return Err("已有同名檔，未覆蓋".into());
            }
            transfer(src, &target).map_err(err)?;
        }
        "delete" => fs::remove_file(src).map_err(err)?,
        _ => return Err("操作與目前狀態不符".into()),
    }
    if removed {
        let folder = src.parent().unwrap();
        let _ = fs::remove_file(folder.join("original.json"));
        let _ = fs::remove_dir(folder);
    }
    Ok(())
}

pub async fn act(State(app): State<Shared>, Body(body): Body) -> ApiResult {
    let action = body["action"].as_str().unwrap_or("");
    if !matches!(action, "hash" | "trash" | "delete" | "restore") {
        return Err(bad("操作不支援"));
    }
    if action == "delete" && body["permanent"] != true {
        return Err(bad("需要確認永久刪除"));
    }
    let ids: HashSet<String> = body["ids"]
        .as_array()
        .ok_or_else(|| bad("請選取模型"))?
        .iter()
        .filter_map(Value::as_str)
        .map(str::to_string)
        .collect();
    if ids.is_empty() {
        return Err(bad("請選取模型"));
    }
    let action = action.to_string();
    let guard = if action != "hash" {
        Some(DIRS_LOCK.lock().await)
    } else {
        None
    };
    let result = blocking(move || {
        let _guard = guard;
        let _place = (action != "hash").then(placing);
        let roots = roots(&app.paths.comfy_root);
        let bin = trash_dir(&app);
        let mut files = scan(&roots, &bin, false);
        files.extend(removed(&bin, &roots));
        let mut index: HashMap<_, _> = files
            .into_iter()
            .map(|(p, v)| (v["id"].as_str().unwrap().to_owned(), (p, v)))
            .collect();
        let mut done = vec![];
        let mut errors = vec![];
        for id in ids {
            let Some((path, row)) = index.remove(&id) else {
                errors.push(json!({"id":id,"error":"清單已變動，請重新整理"}));
                continue;
            };
            let mut item = json!({"id":id,"name":row["name"]});
            let res = if action == "hash" {
                setup::sha256_file(&path)
                    .and_then(|digest| {
                        if stamp(&path)?.0 != id {
                            return Err(io::Error::other("掃描期間檔案已變動"));
                        }
                        item["sha256"] = json!(digest);
                        Ok(())
                    })
                    .map_err(|e| e.to_string())
            } else if app.comfy.live().queue_remaining > 0 || !app.db.open_jobs()?.is_empty() {
                Err("請等生成佇列清空再整理".to_string())
            } else {
                apply(&action, &bin, &path, &row, &roots)
            };
            match res {
                Ok(()) => done.push(item),
                Err(e) => {
                    item["error"] = json!(e);
                    errors.push(item)
                }
            }
        }
        if action != "hash" && !done.is_empty() {
            *OTHER_FAMILIES.lock().unwrap_or_else(|e| e.into_inner()) = None;
        }
        Ok::<Value, ApiError>(json!({"done":done,"errors":errors}))
    })
    .await?;
    ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn model_center_safe_round_trip() {
        let base = std::env::temp_dir().join(format!(
            "model-center-{}-{}",
            std::process::id(),
            chrono::Utc::now().timestamp_micros()
        ));
        let root = base.join("models");
        fs::create_dir_all(&root).unwrap();
        let root = root.canonicalize().unwrap();
        let roots = Roots::from([(root.clone(), ("loras".to_owned(), false))]);
        let bin = base.join("trash/models");
        let src = root.join("sample.safetensors");
        fs::write(&src, b"first").unwrap();
        let row = scan(&roots, &bin, false).pop().unwrap().1;
        assert!(!valid_name("../x.bin"));
        assert!(!valid_name("c:/x.bin"));
        fs::write(&src, b"changed").unwrap();
        assert!(apply("delete", &bin, &src, &row, &roots).is_err());
        let row = scan(&roots, &bin, false).pop().unwrap().1;
        apply("trash", &bin, &src, &row, &roots).unwrap();
        assert!(!src.exists());
        let (copy, entry) = removed(&bin, &roots).pop().unwrap();
        assert!(apply("restore", &bin, &copy, &entry, &Roots::new()).is_err());
        fs::write(&src, b"new").unwrap();
        assert!(apply("restore", &bin, &copy, &entry, &roots).is_err());
        assert_eq!(fs::read(&src).unwrap(), b"new");
        fs::remove_file(&src).unwrap();
        apply("restore", &bin, &copy, &entry, &roots).unwrap();
        assert_eq!(fs::read(&src).unwrap(), b"changed");
        assert!(removed(&bin, &roots).is_empty());
        let row = scan(&roots, &bin, false).pop().unwrap().1;
        apply("delete", &bin, &src, &row, &roots).unwrap();
        assert!(!src.exists());
        fs::remove_dir_all(base).unwrap();
    }
}
