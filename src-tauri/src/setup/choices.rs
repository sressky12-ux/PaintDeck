//! 精靈顯示與實際安裝共用的選項。模型以相對路徑、工具以穩定 ID 計算一次。
use super::*;

#[derive(Default)]
pub(super) struct Options {
    pub maintain: bool,
    pub consent: managed::Consent,
    pub triton: bool,
    pub use_tela: Option<String>,
}

pub(super) fn tela_default(p: &Plan) -> Option<String> {
    let root = crate::tela::root(&p.data_root.join("data"));
    let models = p.models();
    let name = crate::tela::default_model(&root, &models);
    if name.eq_ignore_ascii_case(crate::tela::CHECKPOINT) {
        return None;
    }
    crate::tela::catalog::verify(&root, &models, &name).ok().map(|_| name)
}

pub(super) fn standard_tela(rel: &str) -> bool {
    rel.strip_prefix("tela/diffusion_models/") == Some(crate::tela::CHECKPOINT)
}

pub(super) fn tools(p: &Plan, variant: &str, llama_ok: bool, id: &str) -> Vec<Value> {
    let mut rows = Vec::new();
    let mut add = |id: &str, label: &str, bytes: u64, expanded: u64, volume: &str, ready: bool| {
        rows.push(json!({"id":id,"label":label,"bytes":bytes,"expanded":expanded,"volume":volume,"ready":ready}));
    };
    match id {
        "studio" => {
            for (key, (_, n), sub, label, ok) in studio_tools(p) {
                let expanded = if sub == "node" {
                    150_000_000
                } else {
                    450_000_000
                };
                add(key, label, n, expanded, "data", ok)
            }
        }
        "pe" | "joy" | "pe_35b" => add(
            "llama",
            "llama.cpp",
            llama_files(variant).iter().map(|t| t.1).sum(),
            if variant == "nvidia" {
                1_300_000_000
            } else {
                130_000_000
            },
            "comfy",
            llama_ok,
        ),
        "tela" => add(
            "tela.bin",
            "Tela",
            crate::tela::recommended().size,
            1_500_000_000,
            "tela",
            crate::tela::exe(&crate::tela::root(&p.data_root.join("data"))).is_file(),
        ),
        "tagger" => {
            for &(file, n, sha) in TAGGER_FILES {
                add(
                    &format!("tagger/{file}"),
                    file,
                    n,
                    0,
                    "data",
                    integrity::candidate(&p.tagger().join(file), n, Some(sha)),
                );
            }
        }
        _ => {}
    }
    rows
}

pub(super) fn required(key: &str, id: &str) -> bool {
    match key {
        "node" => matches!(id, "pe" | "joy" | "pe_35b"),
        "snap_nodes" => matches!(id, "anima" | "lite_anima"),
        "moss_nodes" => matches!(id, "moss_4b" | "lite_moss4"),
        "snap_moss_nodes" => matches!(id, "moss_v4" | "moss_cut"),
        "h3_nodes" => matches!(id, "h3" | "lite_h3" | "h3_hq"),
        "tela_nodes" | "tela_paintdeck" => id == "tela",
        _ => false,
    }
}

async fn probe(path: Option<PathBuf>, flag: &str, prefix: &str) -> bool {
    let Some(path) = path else {
        return false;
    };
    let mut cmd = tokio::process::Command::new(path);
    crate::pe::win::no_window(cmd.as_std_mut());
    cmd.kill_on_drop(true)
        .arg(flag)
        .stdin(std::process::Stdio::null());
    tokio::time::timeout(Duration::from_secs(10), cmd.output())
        .await
        .is_ok_and(|out| {
            out.is_ok_and(|v| v.status.success() && v.stdout.starts_with(prefix.as_bytes()))
        })
}

pub(super) async fn studio_issues(p: &Plan) -> Vec<String> {
    let t = p.tools();
    let mut issues = vec![];
    if !probe(crate::studio::find_node_in(&t), "--version", "v").await {
        issues.push("Node.js 未安裝或無法啟動".to_owned());
    }
    let ff = crate::studio::find_ffmpeg_in(&t).or_else(|| {
        if cfg!(windows) {
            None
        } else {
            crate::studio::system_ffmpeg()
        }
    });
    for name in ["ffmpeg", "ffprobe"] {
        if !probe(
            ff.as_ref()
                .map(|f| f.with_file_name(crate::paths::exe(name))),
            "-version",
            name,
        )
        .await
        {
            issues.push(format!("{name} 未安裝或無法啟動"));
        }
    }
    issues
}

impl Setup {
    pub(super) async fn outcomes(
        &self,
        plan: &Plan,
        packs: &[String],
        remaining: &[ModelFile],
        options: &Options,
        python_issue: Option<String>,
    ) {
        let mut checked = Vec::new();
        let mut failures = std::collections::BTreeSet::new();
        let has = |name: &str| packs.iter().any(|id| id == name);
        let studio = if has("studio") {
            studio_issues(plan).await
        } else {
            vec![]
        };
        let assistant = if has("pe") || has("pe_35b") || has("joy") {
            let bin = plan.node().join("bin");
            tokio::task::spawn_blocking(move || health::check_binary(&bin))
                .await
                .unwrap_or_else(|e| Err(e.to_string()))
                .err()
        } else {
            None
        };
        for id in packs {
            let missing: Vec<_> = remaining
                .iter()
                .filter(|m| in_pack(&m.rel, id))
                .map(|m| &m.rel)
                .collect();
            let mut issues = Vec::new();
            for &(key, label, folder) in BUNDLED_NODES {
                if required(key, id)
                    && !plan
                        .comfyui()
                        .join("custom_nodes")
                        .join(folder)
                        .join("__init__.py")
                        .is_file()
                {
                    issues.push(format!("找不到{label}。請在環境健檢確認節點。"));
                }
            }
            if matches!(
                id.as_str(),
                "lite_moss4" | "lite_moss9" | "moss" | "moss_v4"
            ) && moss_support(&plan.comfy_dir) != MossSupport::Ready
            {
                issues.push("原繪圖引擎缺少 MOSS 支援。請選擇維護環境或更新 ComfyUI。".into());
            }
            if capability::image_tools(std::slice::from_ref(id)) {
                if let Some(issue) = &python_issue {
                    issues.push(issue.clone());
                }
            }
            let mut pending = None;
            match id.as_str() {
                "tagger" if !tagger_ok(&plan.tagger()) => {
                    issues.push("WD 反推檔案不完整".to_string())
                }
                "studio" => issues.extend(studio.iter().cloned()),
                "tela" => {
                    issues.extend(studio.iter().cloned());
                    let root = crate::tela::root(&plan.data_root.join("data"));
                    let exe = crate::tela::exe(&root);
                    if !exe.is_file()
                        || tokio::task::spawn_blocking(move || crate::tela::version_of(&exe))
                            .await
                            .ok()
                            .flatten()
                            .is_none()
                    {
                        issues.push("無法啟動 Tela 引擎，請檢查執行檔與驅動。".into());
                    }
                    if let Some(name) = &options.use_tela {
                        if tela_default(plan).as_ref() != Some(name) {
                            issues.push("選取的本機 Tela 底模已移動，請重新選擇。".into());
                        } else {
                            pending = Some("使用本機替代底模，請到影片頁確認相容性。");
                        }
                    }
                }
                "joy" | "pe" | "pe_35b" => issues.extend(assistant.iter().cloned()),
                "h3_hq" => pending = Some("權重與節點分開安裝。請在環境健檢確認 H3 放大節點。"),
                "tagger" => {}
                _ => pending = Some("請開啟繪匣，確認引擎已載入。"),
            }
            failures.extend(issues.iter().cloned());
            let state = if !missing.is_empty() || !issues.is_empty() {
                "incomplete"
            } else if pending.is_some() {
                "pending"
            } else {
                "checked"
            };
            checked.push(
                json!({"id":id,"missing":missing,"issues":issues,"state":state,"next":pending}),
            );
        }
        self.with(|p| {
            p.checked_packs = checked;
            for e in failures {
                if !p.problems.contains(&e) {
                    p.problems.push(e);
                }
            }
        });
    }
}
