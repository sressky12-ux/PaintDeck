//! 掃描本機現有安裝環境與逐項模型／節點檢查。

use super::*;
use super::comfy::{comfy_code, comfy_ok, known_installs, nested_installs};
use super::sysenv::lite_view;

// ---------------------------------------------------------------- 找電腦裡現有的東西
#[cfg(windows)]
pub(crate) fn fixed_drives() -> Vec<PathBuf> {
    use windows_sys::Win32::Storage::FileSystem::{GetDriveTypeW, GetLogicalDrives};
    const DRIVE_FIXED: u32 = 3;
    let mask = unsafe { GetLogicalDrives() };
    (0..26u8)
        .filter(|i| mask & (1 << i) != 0)
        .map(|i| format!("{}:\\", (b'A' + i) as char))
        .filter(|d| {
            let w: Vec<u16> = d.encode_utf16().chain([0]).collect();
            unsafe { GetDriveTypeW(w.as_ptr()) == DRIVE_FIXED }
        })
        .map(PathBuf::from)
        .collect()
}
/// Linux：家目錄，加上外接硬碟常掛的位置（/media/<使用者>/*、/run/media/<使用者>/*、/mnt/*）
#[cfg(not(windows))]
pub(crate) fn fixed_drives() -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = std::env::var_os("HOME").map(PathBuf::from).filter(|h| h.is_dir()).into_iter().collect();
    let user = std::env::var("USER").unwrap_or_default();
    let mut parents = vec![PathBuf::from("/mnt")];
    if !user.is_empty() {
        parents.push(Path::new("/media").join(&user));
        parents.push(Path::new("/run/media").join(&user));
    }
    for d in parents {
        let mut subs: Vec<PathBuf> = std::fs::read_dir(&d).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect();
        subs.sort();
        out.extend(subs);
    }
    out
}

/// 看起來是備份、垃圾桶、系統的資料夾：不往裡面找
pub(crate) fn skip_dir(name: &str) -> bool {
    let n = name.to_lowercase();
    n.starts_with('$')
        || n.starts_with('.')
        || n.contains("待刪除")
        || n.contains("snapshot")
        || n.contains("備份")
        || n.contains("备份")
        || n.contains("_trash")
        || [
            "windows",
            "program files",
            "program files (x86)",
            "programdata",
            "system volume information",
            "recovery",
            "steamlibrary",
            "node_modules",
        ]
        .contains(&n.as_str())
}

/// 找舊安裝最多花這麼久。2026-10-30 有人回報精靈第一步一直「超過 240 秒沒有回應」：硬碟多、硬碟在睡、防毒攔檔案、
/// 網盤掛成本機磁碟（CloudDrive2、RaiDrive、rclone）時，三層掃下來好幾分鐘。時間到就先用找到的，沒掃完的硬碟另外講
pub(super) const FIND_BUDGET: Duration = Duration::from_secs(45);
/// 時間到了再多等這麼久收結果（卡在讀資料夾的那顆硬碟不等）
pub(super) const FIND_GRACE: Duration = Duration::from_secs(2);

/// 找到的舊安裝；unfinished＝時間內沒掃完的硬碟（照傳進來的順序）
#[derive(Debug, Default)]
pub(super) struct Found {
    pub(super) data: Vec<PathBuf>,
    pub(super) comfy: Vec<PathBuf>,
    pub(super) unfinished: Vec<PathBuf>,
}

/// 每個 item 各開一條執行緒跑 f，最多等到 deadline；沒跑完的是 None（那條執行緒自己跑完或卡著，不影響這裡）
pub(super) fn each_until<I, T>(items: &[I], f: impl Fn(I) -> T + Send + Sync + 'static, deadline: Instant) -> Vec<Option<T>>
where
    I: Clone + Send + 'static,
    T: Send + 'static,
{
    let f = Arc::new(f);
    let (tx, rx) = std::sync::mpsc::channel();
    for (i, item) in items.iter().cloned().enumerate() {
        let (tx, f) = (tx.clone(), f.clone());
        std::thread::spawn(move || {
            let _ = tx.send((i, f(item)));
        });
    }
    drop(tx);
    let mut out: Vec<Option<T>> = items.iter().map(|_| None).collect();
    while let Ok((i, v)) = rx.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
        out[i] = Some(v);
    }
    out
}

/// 每顆硬碟往下找三層（X:\a\b\c），收集看起來是生圖站資料、ComfyUI 的資料夾；再加上掃不到的固定位置（known_installs）
pub(super) fn find_installs() -> Found {
    let mut f = find_installs_in(&fixed_drives(), FIND_BUDGET);
    for k in known_installs() {
        if comfy_install(&k) && !f.comfy.iter().any(|c| crate::model_dirs::same(c, &k)) {
            f.comfy.push(k);
        }
    }
    f
}

/// 正在掃的硬碟。上一次時間到放棄了、執行緒卻還卡在那顆硬碟上的，重掃時不再開新的執行緒（不然越重試越多條搶同一顆慢硬碟）
pub(super) static WALKING: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());

/// 掃完（或 panic）就從 WALKING 拿掉
pub(super) struct Walking(pub(super) PathBuf);
impl Drop for Walking {
    fn drop(&mut self) {
        WALKING.lock().unwrap_or_else(|e| e.into_inner()).retain(|x| x != &self.0);
    }
}

/// 每個 root 一條執行緒同時掃，全部最多 budget；結果照 roots 的順序接起來
pub(super) fn find_installs_in(roots: &[PathBuf], budget: Duration) -> Found {
    let deadline = Instant::now() + budget;
    let busy = WALKING.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let todo: Vec<PathBuf> = roots.iter().filter(|r| !busy.contains(r)).cloned().collect();
    let walk = move |r: PathBuf| {
        WALKING.lock().unwrap_or_else(|e| e.into_inner()).push(r.clone());
        let _w = Walking(r.clone());
        walk_installs(&r, deadline)
    };
    let mut results = todo.iter().zip(each_until(&todo, walk, deadline + FIND_GRACE));
    let mut f = Found::default();
    for root in roots {
        let r = if busy.contains(root) { None } else { results.next().and_then(|(_, r)| r) };
        let Some((data, comfy, done)) = r else {
            f.unfinished.push(root.clone());
            continue;
        };
        f.data.extend(data);
        f.comfy.extend(comfy);
        if !done {
            f.unfinished.push(root.clone());
        }
    }
    f
}

/// 一顆硬碟往下找三層；過了 deadline 就停（第三個值＝有沒有掃完）
pub(super) fn walk_installs(root: &Path, deadline: Instant) -> (Vec<PathBuf>, Vec<PathBuf>, bool) {
    let (mut data, mut comfy) = (vec![], vec![]);
    let mut level: Vec<PathBuf> = vec![root.to_path_buf()];
    for depth in 0..3 {
        let mut next = vec![];
        for dir in &level {
            if Instant::now() >= deadline {
                return (data, comfy, false);
            }
            let Ok(rd) = std::fs::read_dir(dir) else {
                continue;
            };
            for e in rd.flatten() {
                if Instant::now() >= deadline {
                    return (data, comfy, false);
                }
                let name = e.file_name().to_string_lossy().to_string();
                if skip_dir(&name) || !e.file_type().map(|t| t.is_dir()).unwrap_or(false) {
                    continue;
                }
                let p = e.path();
                if p.join("data").join("anima.db").is_file() {
                    data.push(p.clone());
                }
                if comfy_install(&p) {
                    comfy.push(p.clone());
                    continue; // ComfyUI 裡面不用再找
                }
                comfy.extend(nested_installs(&p).into_iter().filter(|n| comfy_install(n)));
                if depth < 2 {
                    next.push(p);
                }
            }
        }
        level = next;
    }
    (data, comfy, true)
}

pub(super) fn image_count(data_root: &Path) -> Option<i64> {
    let db = data_root.join("data").join("anima.db");
    let c = rusqlite::Connection::open_with_flags(&db, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
        .ok()?;
    c.query_row(
        "SELECT COUNT(*) FROM images WHERE trashed IS NULL",
        [],
        |r| r.get(0),
    )
    .or_else(|_| c.query_row("SELECT COUNT(*) FROM images", [], |r| r.get(0)))
    .ok()
}

pub(super) fn mtime(p: &Path) -> Value {
    std::fs::metadata(p)
        .and_then(|m| m.modified())
        .ok()
        .map(|t| {
            json!(chrono::DateTime::<chrono::Local>::from(t)
                .format("%Y-%m-%d %H:%M")
                .to_string())
        })
        .unwrap_or(Value::Null)
}

/// 偵測顯示卡最多等這麼久。gpu.rs 的 PowerShell 偵測自己 20 秒會放棄，但 nvidia-smi 沒有逾時（驅動卡死時一直不回來），
/// 精靈第一頁就會永遠「讀取中」。逾時＝None，呼叫端當成偵測失敗（請使用者在第二頁自己選 ComfyUI 版本）
pub(super) const DETECT_TIMEOUT: Duration = Duration::from_secs(40);

/// 在另一條執行緒跑 f，最多等 limit；逾時就不等了（那條執行緒自己跑完或卡著，不影響這裡）
pub(super) fn call_with_timeout<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static, limit: Duration) -> Option<T> {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(f());
    });
    rx.recv_timeout(limit).ok()
}

pub(super) fn detect_guarded(fresh: bool) -> Option<(Vec<Value>, bool)> {
    let r = call_with_timeout(move || gpu::detect(fresh), DETECT_TIMEOUT);
    if r.is_none() {
        eprintln!("[精靈] 偵測顯示卡超過 {} 秒沒有回應，當成偵測失敗", DETECT_TIMEOUT.as_secs());
    }
    r
}

pub fn scan(current: Option<&Config>) -> Value {
    // 偵測顯示卡（最多 DETECT_TIMEOUT）跟掃硬碟同時做，以前一個接一個，最慢要加起來
    let gpu_job = std::thread::spawn(|| detect_guarded(true));
    let Found { mut data, mut comfy, unfinished } = find_installs();
    let installations = reuse::installations();
    let program_dir = std::env::current_exe().ok().and_then(|p| p.parent().map(Path::to_path_buf));
    reuse::include_known(current, &installations, program_dir.as_deref(), &mut data, &mut comfy);
    let data: Vec<Value> = data
        .iter()
        .map(|d| {
            let sib = d.parent().map(|p| p.join("ComfyUI_windows_portable")).filter(|p| comfy_ok(p));
            let mut info = reuse::data_info(d);
            info["modified"] = mtime(&d.join("data/anima.db"));
            info["comfy"] = json!(current.filter(|c| crate::model_dirs::same(&c.data_root, d)).map(|c| c.comfy_dir.clone()).or(sib));
            info
        })
        .collect();
    let comfy: Vec<Value> = comfy
        .iter()
        .map(|c| {
            let v = comfy_version(c);
            json!({"path": c.to_string_lossy(), "version": v, "old": comfy_too_old(v.as_deref())})
        })
        .collect();
    // 硬碟空間也可能卡住（掛載的網盤斷線）：每顆各自問，最多等 10 秒，問不到的不列，併進「沒掃完」一起提醒
    let drives = fixed_drives();
    let usage = each_until(&drives, |d| maint::disk_usage(&d), Instant::now() + Duration::from_secs(10));
    let mut unscanned = unfinished;
    for (d, _) in drives.iter().zip(&usage).filter(|(_, u)| u.is_none()) {
        if !unscanned.contains(d) {
            unscanned.push(d.clone());
        }
    }
    let disks: Vec<Value> = drives
        .iter()
        .zip(usage)
        .filter_map(|(d, u)| {
            u.flatten().map(
                |(free, total)| json!({"drive": d.to_string_lossy(), "free": free, "total": total}),
            )
        })
        .collect();
    // 全新安裝的建議位置：可用空間最大的硬碟（C 槽留給系統，其他硬碟有 80GB 以上就不選 C）
    let best = disks
        .iter()
        .filter(|d| {
            !d["drive"].as_str().unwrap_or("").starts_with('C')
                || disks
                    .iter()
                    .all(|x| x["free"].as_u64().unwrap_or(0) < 80 << 30 || x == *d)
        })
        .max_by_key(|d| d["free"].as_u64().unwrap_or(0))
        .and_then(|d| d["drive"].as_str())
        .map(str::to_string)
        .unwrap_or_else(|| {
            if cfg!(windows) {
                "C:\\".into()
            } else {
                std::env::var("HOME").unwrap_or_else(|_| "/tmp".into())
            }
        });
    let base = PathBuf::from(best).join("AnimaStudio");
    // Linux 沒有免安裝版，精靈自己組的那份就叫 ComfyUI
    let fresh_comfy = if cfg!(windows) { "ComfyUI_windows_portable" } else { "ComfyUI" };
    // 顯示卡：偵測結果、自動判斷的版本、使用者在第二頁選過的（comfy.json）
    let guarded = gpu_job.join().ok().flatten();
    let detect_timeout = guarded.is_none();
    let (gpus, detected) = guarded.unwrap_or_default();
    let prefs = gpu::prefs();
    let plan = gpu::plan_for(&prefs.gpu, &prefs.amd_gfx, &gpus, detected);
    let variant = plan.variant;
    json!({
        "current": current.map(|c| {
            let v = comfy_version(&c.comfy_dir);
            json!({"data_root": c.data_root.to_string_lossy(), "comfy_dir": c.comfy_dir.to_string_lossy(), "problem": c.problem(),
                   "version": v, "old": comfy_too_old(v.as_deref())})
        }),
        "installations": installations, "program_dir": program_dir,
        "data": data, "comfy": comfy, "disks": disks, "gpus": gpus, "driver_min": gpu::DRIVER_MIN, "driver_min_legacy": gpu::DRIVER_MIN_LEGACY,
        // 時間內沒掃完的硬碟（找舊安裝）：精靈提醒「在那裡的話第二頁自己指定」
        "unscanned": unscanned.iter().map(|d| d.to_string_lossy()).collect::<Vec<_>>(),
        "comfy_min_version": COMFY_MIN_VERSION,
        "os": std::env::consts::OS, "variant": variant, "windows_build": gpu::windows_build(), "lite": lite_view(&gpus, ram_total()),
        "detected": detected, "detect_timeout": detect_timeout, "gpu": plan.view(), "auto": gpu::auto_plan(&gpus, detected).view(),
        "prefs": prefs, "amd_choices": gpu::AMD_GFX_CHOICES.iter().map(|(g, l)| json!({"gfx": g, "label": l})).collect::<Vec<_>>(),
        "vcredist": {"ok": vcredist_ok(), "version": vcredist_version().map(|(a, b, c)| format!("{a}.{b}.{c}"))},
        "fresh": {"data_root": base.join("anima_data").to_string_lossy(), "comfy_dir": base.join(fresh_comfy).to_string_lossy()},
        // Linux 是 Python＋原始碼＋pip 裝的 PyTorch：大小只能估（PyTorch 依顯示卡約 1～4GB）
        "comfy_download": {"version": COMFY_VERSION, "size": if cfg!(windows) { comfy_package(variant, plan.legacy).1 } else { LINUX_PYTHON.1 + 3_500_000_000 },
                           "variant": variant, "legacy": plan.legacy, "linux": !cfg!(windows)},
    })
}

// ---------------------------------------------------------------- 檢查每一項
pub(super) struct Plan {
    pub(super) data_root: PathBuf,
    pub(super) comfy_dir: PathBuf,
    /// 找 ComfyUI 的 Python 的選項（精靈第二頁填的、還沒存進 comfy.json 的值；沒給就照 comfy.json）
    pub(super) opt: PyOpt,
}

impl Plan {
    pub(super) fn comfyui(&self) -> PathBuf {
        comfyui_dir(&self.comfy_dir)
    }
    pub(super) fn models(&self) -> PathBuf {
        self.comfyui().join("models")
    }
    pub(super) fn node(&self) -> PathBuf {
        self.comfyui().join("custom_nodes").join(NODE)
    }
    pub(super) fn tagger(&self) -> PathBuf {
        self.data_root.join("data").join("models").join("tagger")
    }
    pub(super) fn dl(&self) -> PathBuf {
        self.data_root.join("data").join("_dl") // 下載暫存（.part、壓縮檔）
    }
    pub(super) fn tools(&self) -> PathBuf {
        self.data_root.join("data").join("tools")
    }
    /// llama.cpp 裝好了沒。A 卡、Intel、CPU 還要是 Vulkan 版：舊版精靈在 A 卡電腦上也裝 CUDA 版，那版用不了 A 卡（只會用 CPU），要補裝。
    /// 偵測失敗（unknown）不知道是哪張卡：有裝就算，不去蓋掉別人的 CUDA 版
    /// 版本比 LLAMA_MIN_BUILD 舊（讀不了 Qwen4）也算沒裝好，重跑「AI 改寫」會換新版
    pub(super) fn llama_ok(&self, variant: &str) -> bool {
        let bin = self.node().join("bin");
        let vulkan = if cfg!(windows) { "ggml-vulkan.dll" } else { "libggml-vulkan.so" };
        bin.join(crate::paths::exe("llama-server")).is_file()
            && (matches!(variant, "nvidia" | "unknown") || bin.join(vulkan).is_file())
            && llama_build(&bin) >= LLAMA_MIN_BUILD
    }
}

/// 影音工作台的一項工具：（項目、網址與大小、tools 底下的資料夾、顯示名稱、裝了沒）
pub(super) type StudioTool = (&'static str, (&'static str, u64), &'static str, &'static str, bool);

pub(super) fn studio_tools(p: &Plan) -> [StudioTool; 2] {
    let t = p.tools();
    [
        ("tools/node", NODEJS, "node", "Node.js 24（剪輯台）", crate::studio::find_node_in(&t).is_some()),
        // Linux 不下載 ffmpeg（沒有固定版本的官方編好的檔）：系統有裝就算有（install_tools 會叫使用者用套件管理員裝）
        ("tools/ffmpeg", FFMPEG, "ffmpeg", "ffmpeg 9.0.2（拆幀、接影片）",
         crate::studio::find_ffmpeg_in(&t).is_some() || (!cfg!(windows) && crate::studio::system_ffmpeg().is_some())),
    ]
}

#[derive(Clone)]
pub(super) struct ModelFile {
    pub(super) rel: String,
    pub(super) size: u64,
    pub(super) url: Option<String>,
    /// 清單裡的說明（LoRA 是它的名字，例如 Flat Color - Style）
    pub(super) note: Option<String>,
    /// 來源公布的 SHA256（小寫十六進位；tools\check_models.py --fix 補的）。有寫就在下載完核對
    pub(super) sha256: Option<String>,
}

/// 進度頁上一個模型檔的名字：「功能包・種類：檔名」（清單裡 LoRA 有自己的名字就用那個），不露出 diffusion_models/… 這種資料夾路徑
pub(super) fn model_label(m: &ModelFile) -> String {
    let (kind, name) = m.rel.split_once('/').unwrap_or(("", m.rel.as_str()));
    // models/tela/diffusion_models/… 照裡面那層算種類
    let (kind, name) = if kind.eq_ignore_ascii_case("tela") { name.split_once('/').unwrap_or((kind, name)) } else { (kind, name) };
    let file = name.rsplit('/').next().unwrap_or(name);
    let pack = PACKS.iter().find(|p| p.0 == pack_of(&m.rel)).map(|p| p.1).unwrap_or("其他");
    let what = match kind.to_lowercase().as_str() {
        "diffusion_models" => "主模型",
        "text_encoders" => "文字編碼器",
        "vae" => "VAE（影像解碼器）",
        "loras" => "LoRA",
        "model_patches" => "構圖控制",
        "upscale_models" => "放大模型",
        "checkpoints" => "偵測模型",
        "background_removal" => "去背模型",
        "geometry_estimation" => "深度估計模型",
        "llm" => "語言模型",
        _ => "模型",
    };
    match m.note.as_deref().filter(|n| kind.eq_ignore_ascii_case("loras") && !n.trim().is_empty()) {
        Some(n) => format!("{pack}・{what}：{} （{file}）", n.trim()),
        None => format!("{pack}・{what}：{file}"),
    }
}

pub(super) fn manifest(res: &Path, which: &str) -> Vec<ModelFile> {
    let p = res.join("share").join(format!("models_{which}.json"));
    let v: Value = std::fs::read(&p)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or(json!([]));
    v.as_array()
        .into_iter()
        .flatten()
        .filter_map(|e| {
            Some(ModelFile {
                rel: e["path"].as_str()?.to_string(),
                size: e["size"].as_u64()?,
                url: e["url"].as_str().map(str::to_string),
                note: e["note"].as_str().map(str::to_string),
                sha256: e["sha256"]
                    .as_str()
                    .filter(|h| h.len() == 64 && h.bytes().all(|b| b.is_ascii_hexdigit()))
                    .map(str::to_ascii_lowercase),
            })
        })
        .filter(|m| {
            m.rel
                .split('/')
                .all(|s| !s.is_empty() && s != ".." && !s.contains([':', '\\']))
        }) // 只能在 models 底下
        .collect()
}

pub(super) fn rel_path(base: &Path, rel: &str) -> PathBuf {
    rel.split('/').fold(base.to_path_buf(), |p, s| p.join(s))
}

/// 清單裡還缺的模型。外部模型資料夾（model_dirs.rs，電腦裡本來就有的）和使用者自己 ComfyUI 的 extra_model_paths.yaml
/// 指到的資料夾裡檔名、大小、子資料夾都對的也算有
pub(super) fn missing_models(res: &Path, models: &Path, which: &str, extra: &[crate::model_dirs::Dir]) -> Vec<ModelFile> {
    let mut all: Vec<crate::model_dirs::Dir> = extra.to_vec();
    if let Some(c) = models.parent() {
        all.extend(crate::model_dirs::comfy_extra(c).into_iter().filter(|d| d.path.is_dir()).map(|d| crate::model_dirs::Dir {
            kind: d.kind,
            path: d.path,
            source: "comfy_yaml".into(),
            added: String::new(),
        }));
    }
    let newer = adopted_sizes(models);
    let alias = aliases(models);
    let files = manifest(res, which);
    let wanted: Vec<_> = files.iter().filter(|m| m.rel.starts_with("LLM/") && m.rel.to_lowercase().contains("35b"))
        .map(|m| (m.rel.as_str(), m.size)).collect();
    let known = if wanted.is_empty() { vec![] } else {
        let extra = all.iter().filter(|d| d.kind.eq_ignore_ascii_case("LLM")).map(|d| d.path.clone()).collect();
        crate::pe::Core::installed_qwen(models, extra, &wanted)
    };
    files.into_iter()
        .filter(|m| !known.contains(&m.rel))
        .filter(|m| !alias.get(&m.rel).is_some_and(|f| std::fs::metadata(f).is_ok_and(|md| md.len() == m.size)))
        .filter(|m| {
            // 清單的版本，或之前照來源新版下載的版本（adopted_sizes），哪個都算有
            let sizes = [Some(m.size), newer.get(&m.rel).copied()];
            let (kind, sub) = m.rel.split_once('/').unwrap_or((&m.rel, ""));
            !sizes.into_iter().flatten().any(|s| {
                std::fs::metadata(rel_path(models, &m.rel)).is_ok_and(|md| md.len() == s)
                    || crate::model_dirs::find(&all, kind, sub, Some(s)).is_some()
            })
        })
        .collect()
}

/// 精靈照來源新版下載的模型（上傳的人換了檔，大小跟清單不同）記在模型資料夾這個檔：{"loras/x.safetensors": {"size":…, "url":…, "at":…}}。
/// 記在模型旁邊（不是資料夾的 data），換資料位置或用別的方式開精靈也找得到
pub(super) const ADOPTED_FILE: &str = "anima_model_versions.json";

/// 模型相對路徑 → 照來源新版下載的大小
pub(super) fn adopted_sizes(models: &Path) -> std::collections::HashMap<String, u64> {
    let v: Value = std::fs::read(models.join(ADOPTED_FILE))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or(json!({}));
    v.as_object()
        .into_iter()
        .flatten()
        .filter_map(|(k, e)| Some((k.clone(), e["size"].as_u64()?)))
        .collect()
}

pub(super) fn remember_adopted(models: &Path, rel: &str, size: u64, url: &str) -> std::io::Result<()> {
    let p = models.join(ADOPTED_FILE);
    let mut v: Value = std::fs::read(&p)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .filter(Value::is_object)
        .unwrap_or(json!({}));
    v[rel] = json!({"size": size, "url": url, "at": chrono::Local::now().format("%Y-%m-%d %H:%M").to_string()});
    std::fs::write(&p, serde_json::to_vec_pretty(&v).unwrap_or_default())
}

/// 清單裡的 LoRA 在別的地方已經有一模一樣的檔（same_lora_elsewhere 找到的）：{"loras/x.safetensors": "D:\…\實際的檔"}，記在模型資料夾。
/// 2026-10-31 使用者：「如果檢測到同樣的個別lora則不重覆安裝那個各別的lora」
pub(super) const ALIAS_FILE: &str = "anima_model_aliases.json";

pub(super) fn aliases(models: &Path) -> std::collections::HashMap<String, PathBuf> {
    let v: Value = std::fs::read(models.join(ALIAS_FILE))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or(json!({}));
    v.as_object()
        .into_iter()
        .flatten()
        .filter_map(|(k, e)| Some((k.clone(), PathBuf::from(e.as_str()?))))
        .collect()
}

pub(super) fn remember_alias(models: &Path, rel: &str, found: &Path) -> std::io::Result<()> {
    let p = models.join(ALIAS_FILE);
    let mut v: Value = std::fs::read(&p)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .filter(Value::is_object)
        .unwrap_or(json!({}));
    v[rel] = json!(found.to_string_lossy());
    std::fs::write(&p, serde_json::to_vec_pretty(&v).unwrap_or_default())
}

/// 清單裡的這顆 LoRA，在 loras 底下（含外部資料夾）別的路徑已經有一模一樣的檔？大小一樣的才算 SHA256（cache 記算過的，
/// 同一次安裝很多顆一樣大的 LoRA 不重算）；清單沒寫 SHA256 的不猜
pub(super) fn same_lora_elsewhere(index: &[(PathBuf, u64)], cache: &mut std::collections::HashMap<PathBuf, String>, m: &ModelFile) -> Option<PathBuf> {
    let want = m.sha256.as_deref()?;
    index.iter().filter(|(_, n)| *n == m.size && m.size > 0).map(|(p, _)| p).find(|p| {
        if !cache.contains_key(*p) {
            let h = sha256_file(p).unwrap_or_default();
            cache.insert(p.to_path_buf(), h);
        }
        cache[*p] == want
    }).cloned()
}

/// 清單裡的這顆 LoRA（rel）在別的地方已經有一模一樣的檔：先看記過的別名，沒有再找大小＋SHA256 一樣的（找到就記下來）。
/// 生成頁缺檔一鍵下載（/api/models/fetch_listed）用；不是 LoRA、清單沒有、沒寫 SHA256 的都回 None
pub(crate) fn lora_elsewhere(res: &Path, models: &Path, extra: &[crate::model_dirs::Dir], rel: &str) -> Option<PathBuf> {
    if !rel.starts_with("loras/") {
        return None;
    }
    let m = manifest(res, "full").into_iter().find(|m| m.rel == rel)?;
    if let Some(f) = aliases(models).remove(rel).filter(|f| std::fs::metadata(f).is_ok_and(|md| md.len() == m.size)) {
        return Some(f);
    }
    let index = crate::model_dirs::size_index(models, extra, "loras");
    let f = same_lora_elsewhere(&index, &mut Default::default(), &m)?;
    if let Err(e) = remember_alias(models, rel, &f) {
        eprintln!("[LoRA 別名] 記不下來：{e}");
    }
    Some(f)
}

/// 程式附的備註裡，由程式管的欄位（使用者在 LoRA 頁改的也是這些；AI 認識 LoRA 寫的 agent 不在內）
pub(super) const NOTE_FIELDS: &[&str] = &["title", "note", "triggers", "strength", "min", "max", "base_model"];

/// 26.1031.2 附的備註（那時還沒記 bundle_sig）後來改過的原文：資料庫裡還是這段＝使用者沒改過，可以換新版
pub(super) const LEGACY_NOTES: &[&str] = &[
    "【改圖】風格混搭的編輯 LoRA。原作者是配 ostris 的 MOSS Edit 節點包用；繪匣的「照指令改圖」沒驗證過能不能直接用",
    "【改圖】給一張角色圖當 Picture 1，再寫新場景，畫出同一個角色（臉、髮型、衣服、畫風）。原作者配 ostris 的 MOSS Edit 節點包；繪匣的「照指令改圖」沒驗證過",
];

/// 這筆備註「程式管的欄位」的指紋：補進資料庫時記在 bundle_sig，之後一樣＝使用者沒改過，程式改版可以跟著更新
pub(super) fn note_sig(m: &Value) -> String {
    use sha2::{Digest, Sha256};
    let sub: Vec<Value> = NOTE_FIELDS.iter().map(|k| m.get(*k).cloned().unwrap_or(Value::Null)).collect();
    Sha256::digest(Value::Array(sub).to_string().as_bytes()).iter().map(|b| format!("{b:02x}")).collect()
}

/// 開站時把程式附的 LoRA 備註（resources\share\lora設定.json 的 lora_meta）併進資料庫，回傳補／更新了幾筆：
/// 資料庫沒有的 key 補上；有的話，程式管的欄位使用者沒改過（bundle_sig 對得上）才換成新版，改過的不蓋、AI 寫的 agent 留著。
/// roots 底下的 LoRA 檔名跟某個備註一樣、卻放在別的資料夾（例如照合集 README 放進 loras\Excellent-Loras-for-MossImage\），用實際的名稱也一樣處理。
/// 2026-10-31 使用者：「把每個LoRa都分別寫個備註…讓助手和各別的user一看就知道那個lora是幹啥用的」
pub fn merge_lora_notes(db: &Db, res: &Path, roots: &[PathBuf]) -> usize {
    let Ok(v) = std::fs::read(res.join("share").join("lora設定.json")).map_err(|e| e.to_string()).and_then(|b| serde_json::from_slice::<Value>(&b).map_err(|e| e.to_string())) else {
        return 0;
    };
    let Some(bundled) = v["lora_meta"].as_object() else { return 0 };
    let Ok(have) = db.lora_meta() else { return 0 };
    let base = |k: &str| k.rsplit(['/', '\\']).next().unwrap_or(k).to_lowercase();
    let by_base: std::collections::HashMap<String, &Value> = bundled.iter().map(|(k, m)| (base(k), m)).collect();
    let mut want: Vec<(String, &Value)> = bundled.iter().filter(|(_, m)| m.is_object()).map(|(k, m)| (k.clone(), m)).collect();
    for r in roots {
        for f in files_under(r).into_iter().filter(|f| f.extension().is_some_and(|x| x.eq_ignore_ascii_case("safetensors"))) {
            let Ok(rel) = f.strip_prefix(r) else { continue };
            let name = rel.to_string_lossy().replace('/', "\\");
            if want.iter().any(|(k, _)| *k == name) {
                continue;
            }
            if let Some(m) = by_base.get(&base(&name)).filter(|m| m.is_object()) {
                want.push((name, m));
            }
        }
    }
    let mut batch: Vec<(String, Value)> = Vec::new();
    for (k, b) in want {
        let sig = note_sig(b);
        let next = match have.get(&k) {
            None => {
                let mut m = b.clone();
                m["bundle_sig"] = json!(sig);
                m
            }
            Some(cur) => {
                let untouched = match cur.get("bundle_sig").and_then(Value::as_str) {
                    Some(s) => s == note_sig(cur),
                    None => cur.get("note").and_then(Value::as_str).is_some_and(|n| LEGACY_NOTES.contains(&n)),
                };
                if !untouched || note_sig(cur) == sig {
                    continue;
                }
                let mut m = cur.clone();
                for f in NOTE_FIELDS {
                    match b.get(*f) {
                        Some(x) => m[*f] = x.clone(),
                        None => {
                            m.as_object_mut().map(|o| o.remove(*f));
                        }
                    }
                }
                m["bundle_sig"] = json!(sig);
                m
            }
        };
        batch.push((k, next));
    }
    // 整批一次 transaction 寫入（見 db::set_lora_meta_many）；失敗就整批不算，
    // 下次開站 have 仍是舊的，會重新併一次。
    if db.set_lora_meta_many(&batch).is_ok() {
        batch.len()
    } else {
        0
    }
}

/// 設定頁「模型總覽」：安裝精靈的清單（基本版、完整版）還缺哪些（外部模型資料夾裡有的也算有）。
/// 每一項的 maybe＝沒找到同名的檔，但同一類裡有大小完全一樣、檔名不同的檔（多半是改過名字的同一個模型）：附上那個檔的路徑，
/// 沒有就是 null。這種檔不算「有」（內建流程寫死檔名，直接當有會找不到），只是提醒使用者可能不用重新下載
pub(crate) fn missing_report(res: &Path, models: &Path, extra: &[crate::model_dirs::Dir]) -> Value {
    let mut indexes: std::collections::HashMap<String, Vec<(PathBuf, u64)>> = Default::default();
    let mut list = |which: &str| -> Vec<Value> {
        missing_models(res, models, which, extra)
            .iter()
            .map(|m| {
                let kind = m.rel.split('/').next().unwrap_or("").to_string();
                let idx = indexes.entry(kind.clone()).or_insert_with(|| crate::model_dirs::size_index(models, extra, &kind));
                let maybe = crate::model_dirs::find_renamed(idx, &m.rel, m.size).map(|p| p.to_string_lossy().to_string());
                json!({"rel": m.rel, "size": m.size, "download": m.url.is_some(), "maybe": maybe})
            })
            .collect()
    };
    json!({"basic": list("basic"), "full": list("full"),
           "total": {"basic": manifest(res, "basic").len(), "full": manifest(res, "full").len()}})
}

/// 安裝精靈「掃描這台電腦已有的模型」要比對的清單（完整版包含基本版）
pub(crate) fn manifest_wants(res: &Path) -> Vec<crate::model_dirs::Want> {
    let mut v: Vec<crate::model_dirs::Want> = vec![];
    for which in ["basic", "full"] {
        for m in manifest(res, which) {
            if !v.iter().any(|w| w.rel == m.rel) {
                v.push(crate::model_dirs::Want { rel: m.rel, size: m.size });
            }
        }
    }
    v
}

/// 安裝清單（完整版）裡某個檔（相對 models 的路徑，例如 loras/moss/xxx.safetensors）的（大小, 網址, sha256）；
/// 清單沒有＝None。生成頁缺 MOSS LoRA 時一鍵下載用（/api/models/fetch_listed），只認清單、不收網頁給的網址
pub(crate) fn listed_file(res: &Path, rel: &str) -> Option<(u64, String, Option<String>)> {
    manifest(res, "full").into_iter().find(|m| m.rel == rel).and_then(|m| Some((m.size, m.url?, m.sha256)))
}

/// 開站時把程式附帶、已經裝進這份 ComfyUI 的東西換成這一版的（2026-10-31 使用者：「不管更新了什麼，能上的就直接上。
/// 儘量讓別人用到的跟我是一樣的」）：AI 改寫節點（有裝才換）、工作流程、附帶 LoRA、MOSS 補丁（moss_support＝Patchable 才蓋）。
/// 內容不一樣的舊檔（舊版，或使用者自己改過的）先搬到 ComfyUI 旁邊的 待刪除\繪匣更新備份_<時間>\。
/// 回傳換了哪幾樣（給畫面提醒重開 ComfyUI）；都一樣＝空的。在 ComfyUI 開起來之前呼叫（main.rs start_main）
pub fn sync_bundled(comfy_dir: &Path, res: &Path) -> Vec<String> {
    let Some(layout) = comfy_layout(comfy_dir) else { return vec![] };
    let code = comfy_code(comfy_dir);
    let comfyui = layout.root.clone();
    let extras = res.join("extras");
    let backup = code.parent().unwrap_or(&code).join("待刪除").join(format!("繪匣更新備份_{}", chrono::Local::now().format("%Y%m%d_%H%M%S")));
    let not_cache = |f: &Path| !f.components().any(|c| c.as_os_str() == "__pycache__") && f.extension().is_none_or(|x| x != "pyc");
    let node = comfyui.join("custom_nodes").join(NODE);
    let mut jobs: Vec<(&str, PathBuf, PathBuf, PathBuf)> = vec![];
    if node.join("__init__.py").is_file() || node.join("pe_core.py").is_file() {
        jobs.push(("AI 改寫節點", extras.join(NODE), node, backup.join("custom_nodes").join(NODE)));
    }
    // 繪匣自己的 MOSS 小節點（4B 文字編碼器）：不管有沒有勾過什麼都放，沒用到也不佔資源
    jobs.push(("MOSS 小節點", extras.join(MOSS_NODES), comfyui.join("custom_nodes").join(MOSS_NODES), backup.join("custom_nodes").join(MOSS_NODES)));
    jobs.push(("H3 小節點", extras.join(H3_NODES), comfyui.join("custom_nodes").join(H3_NODES), backup.join("custom_nodes").join(H3_NODES)));
    jobs.push(("Anima SnapRef v3 節點", extras.join("snapref"), comfyui.join("custom_nodes").join("snapref"), backup.join("custom_nodes").join("snapref")));
    jobs.push(("SnapRef-Moss 節點", extras.join(SNAPREF_MOSS_NODES), comfyui.join("custom_nodes").join(SNAPREF_MOSS_NODES), backup.join("custom_nodes").join(SNAPREF_MOSS_NODES)));
    jobs.push(("漫畫小節點", extras.join(COMIC_NODES), comfyui.join("custom_nodes").join(COMIC_NODES), backup.join("custom_nodes").join(COMIC_NODES)));
    jobs.push(("工作流程", extras.join("workflows"), comfyui.join("user").join("default").join("workflows"), backup.join("user").join("default").join("workflows")));
    jobs.push(("附帶 LoRA", extras.join("loras"), comfyui.join("models").join("loras"), backup.join("models").join("loras")));
    let mut done = vec![];
    for (label, src, dst, bak) in jobs {
        match overlay(&src, &dst, &bak, true, not_cache) {
            Ok((0, _)) => {}
            Ok((n, _)) => {
                eprintln!("[更新元件] {label}：換了 {n} 個檔");
                done.push(label.to_string());
            }
            Err(e) => eprintln!("[更新元件] {label} 失敗：{e}"),
        }
    }
    if !layout.desktop && moss_support(comfy_dir) == MossSupport::Patchable {
        match moss_apply(&extras.join("comfy_moss"), &code, &backup, true) {
            Ok((0, _)) => {}
            Ok((n, _)) => {
                eprintln!("[更新元件] MOSS-Image 支援：換了 {n} 個檔");
                done.push("MOSS-Image 支援".to_string());
            }
            Err(e) => eprintln!("[更新元件] MOSS-Image 支援失敗：{e}"),
        }
    }
    done
}

/// sync_bundled 換了東西、ComfyUI 卻早就開著（不是生圖站開的，或生圖站重開前就在跑）：要重開 ComfyUI 才生效，
/// 生成頁顯示提醒（/api/state 的 models.comfy_updated）；重開 ComfyUI（/api/models/restart_comfy）後清掉
static UPDATED: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());
pub fn set_updated(v: Vec<String>) {
    *UPDATED.lock().unwrap_or_else(|e| e.into_inner()) = v;
}
pub fn updated() -> Vec<String> {
    UPDATED.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// 讀圖用的 mmproj 從哪下載：完整版清單裡 LLM/ 底下、檔名有 mmproj 又有 fam（qwen3.5／qwen3.6，跟 pe.rs 找檔的規則一樣）的那一筆。
/// 回傳（檔名, 大小, 網址, sha256）；清單裡沒有（例如 35B 是使用者自己下載的）＝None
pub(crate) fn mmproj_source(res: &Path, fam: &str) -> Option<(String, u64, String, Option<String>)> {
    manifest(res, "full").into_iter().find_map(|m| {
        let name = m.rel.strip_prefix("LLM/")?.to_string();
        let low = name.to_lowercase();
        (low.contains("mmproj") && low.contains(fam) && !name.contains('/')).then_some(())?;
        Some((name, m.size, m.url?, m.sha256))
    })
}

/// 檔案的 SHA256（小寫十六進位）。大檔要好幾秒，放在 spawn_blocking 裡呼叫
pub(crate) fn sha256_file(p: &Path) -> std::io::Result<String> {
    use sha2::{Digest, Sha256};
    use std::io::Read;
    let mut f = std::fs::File::open(p)?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(h.finalize().iter().map(|b| format!("{b:02x}")).collect())
}
