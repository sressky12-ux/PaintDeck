//! Only the shipped catalog supplies executable packages or remote locations.
use super::{api_models, bad, blocking, internal, ApiResult, Shared};
use axum::{extract::State, response::IntoResponse, Json};
use serde::Deserialize;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
#[derive(Deserialize)]
pub(super) struct Request {
    #[serde(default)]
    models: Vec<String>,
    #[serde(default)]
    nodes: Vec<String>,
    #[serde(default)]
    install: bool,
}
#[derive(Deserialize)]
struct Entry {
    name: String,
    url: String,
    sha: String,
    size: u64,
    rel: Option<String>,
    slug: Option<String>,
}
#[derive(Deserialize)]
struct Catalog {
    models: Vec<Entry>,
    nodes: Vec<Entry>,
}
fn catalog() -> Catalog {
    serde_json::from_str(include_str!("film_assets.json")).expect("validated release catalog")
}
fn find_node(n: &str) -> &str {
    match n {
        "comfyui-kjnodes" => "ComfyUI-KJNodes",
        "comfyui_nvidia_rtx_nodes" => "Nvidia_RTX_Nodes_ComfyUI",
        "lokken-videotools" => "ComfyUI-Lokken-VideoTools",
        _ => n,
    }
}
fn scan(app: &Shared, r: &Request) -> (Vec<(Entry, PathBuf)>, Vec<String>, Vec<String>) {
    let mut db = catalog();
    let models = app.paths.comfy_root.join("models");
    let nodes = app.paths.comfy_root.join("custom_nodes");
    let mut missing = vec![];
    let mut unknown = vec![];
    let mut installed = vec![];
    let wants = crate::setup::manifest_wants(&app.paths.res);
    let mut seen = std::collections::BTreeSet::new();
    for item in &r.models {
        let name = super::basename(&item.replace('\\', "/"));
        if name.is_empty() || !seen.insert(name.clone()) {
            continue;
        }
        if !db.models.iter().any(|x| x.name == name) {
            let mut choices = wants.iter().filter(|x| super::basename(&x.rel) == name);
            if let Some(m) = choices.next() {
                if choices.next().is_none() {
                    if let Some((size, url, Some(sha))) =
                        crate::setup::listed_file(&app.paths.res, &m.rel)
                    {
                        db.models.push(Entry {
                            name: name.clone(),
                            url,
                            sha,
                            size,
                            rel: Some(m.rel.clone()),
                            slug: None,
                        });
                    }
                }
            }
        }
        if let Some(i) = db.models.iter().position(|m| m.name == name) {
            let e = db.models.remove(i);
            let dest = models.join(e.rel.as_ref().unwrap());
            if dest.is_file() {
                if dest.metadata().is_ok_and(|m| m.len() == e.size) {
                    installed.push(name)
                } else {
                    unknown.push(format!("{name}（同名檔大小不同）"))
                }
            } else {
                missing.push((e, dest))
            }
        } else if app
            .paths
            .lora_roots()
            .iter()
            .chain(app.paths.unet_roots().iter())
            .any(|dir| crate::comfy::join_inside(dir, item).is_some_and(|p| p.is_file()))
        {
            installed.push(name)
        } else {
            unknown.push(name)
        }
    }
    for id in &r.nodes {
        let alias = find_node(id);
        if let Some(e) = db
            .nodes
            .iter()
            .find(|e| e.name.eq_ignore_ascii_case(alias) || e.slug.as_deref() == Some(alias))
        {
            if !seen.insert(e.name.clone()) {
                continue;
            }
            let dest = nodes.join(&e.name);
            if dest.join("__init__.py").is_file() {
                installed.push(e.name.clone())
            } else if dest.exists() {
                unknown.push(format!("{}（目錄已有其他內容）", e.name))
            } else {
                missing.push((
                    Entry {
                        name: e.name.clone(),
                        slug: e.slug.clone(),
                        url: e.url.clone(),
                        sha: e.sha.clone(),
                        size: e.size,
                        rel: None,
                    },
                    dest,
                ))
            }
        } else {
            unknown.push(id.clone())
        }
    }
    (missing, unknown, installed)
}
static INSTALL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
async fn fetch(entry: &Entry, dest: &Path) -> Result<(), String> {
    let parent = dest.parent().ok_or("找不到安裝目錄")?;
    tokio::fs::create_dir_all(parent)
        .await
        .map_err(|e| e.to_string())?;
    if dest.exists() {
        return Err("目標已存在，請重新檢查".to_string());
    }
    if entry.rel.is_some() {
        return api_models::download_wait(
            entry.url.clone(),
            dest.to_owned(),
            entry.size,
            Some(entry.sha.clone()),
        )
        .await;
    }
    let file = parent
        .parent()
        .ok_or("找不到下載位置")?
        .join(format!("paintdeck-{}.zip", entry.sha));
    let f = file.clone();
    let digest = entry.sha.clone();
    if !blocking(move || {
        crate::setup::sha256_file(&f).is_ok_and(|h| h.eq_ignore_ascii_case(&digest))
    })
    .await
    {
        api_models::download_wait(
            entry.url.clone(),
            file.clone(),
            entry.size,
            Some(entry.sha.clone()),
        )
        .await?;
    }
    let dst = dest.to_owned();
    let sha = entry.sha.clone();
    blocking(move || {
        if crate::setup::sha256_file(&file).map_err(|e| e.to_string())? != sha {
            return Err("外掛雜湊驗證失敗".into());
        }
        let tmp = tempfile::Builder::new()
            .prefix(".pd-stage-")
            .tempdir_in(dst.parent().unwrap())
            .map_err(|e| e.to_string())?;
        crate::setup::unpack_all(std::slice::from_ref(&file), tmp.path())?;
        let source = std::fs::read_dir(tmp.path())
            .map_err(|e| e.to_string())?
            .flatten()
            .map(|p| p.path())
            .find(|p| p.join("__init__.py").is_file())
            .ok_or("外掛目錄不完整")?;
        std::fs::rename(source, dst).map_err(|e| e.to_string())?;
        let _ = std::fs::remove_file(file);
        Ok(())
    })
    .await
}
pub(super) async fn inspect(State(app): State<Shared>, Json(r): Json<Request>) -> ApiResult {
    let _guard = if r.install {
        Some(INSTALL.lock().await)
    } else {
        None
    };
    let install = r.install;
    if r.models.len() + r.nodes.len() > 4096 {
        return Err(bad("請分批核對模型和節點"));
    }
    let (files, unknown, mut installed) = blocking(move || scan(&app, &r)).await;
    let mut needed: Vec<Value> = vec![];
    for (entry, dest) in files {
        if install {
            fetch(&entry, &dest).await.map_err(bad)?;
            if !dest.exists() {
                return Err(internal("完成下載但未找到檔案"));
            }
            installed.push(entry.name);
        } else {
            needed.push(json!({"name":entry.name,"size":entry.size,"node":entry.rel.is_none(),"source":entry.slug}))
        }
    }
    Ok(Json(json!({"needed":needed,"unknown":unknown,"installed":installed})).into_response())
}
#[cfg(test)]
mod tests {
    #[test]
    fn assets_pinned() {
        let db = super::catalog();
        assert_eq!(db.nodes.len(), 6);
        for e in db.nodes.iter().chain(&db.models) {
            assert_eq!(e.sha.len(), 64);
            assert!(e.size > 0 && e.url.starts_with("https://") && !e.url.contains("/main/"))
        }
    }
}
