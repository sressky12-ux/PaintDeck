//! H3 影片台的 API（2026-10-22）：導演頁的「H3 影片」分頁。設計在 design\H3影片台設計.md。
//! 節點圖在 h3.rs；雲端的上傳素材、送圖收成品在 api_cloud.rs（upload_input、run_graph）。
//!
//! - GET  /api/h3/info：玩法範本、雲端／本機能不能跑、有哪些模型
//! - POST /api/h3/media：素材（圖庫的圖或影片、上傳的檔）放進 input，影片轉 24fps、預設截到 15 秒（max_secs 可改，0＝整支）
//! - POST /api/h3/generate：背景送出（雲端或本機），進度從 websocket 收 type=h3
//! - POST /api/h3/stop：停掉某個工作
//! - POST /api/h3/write：用改寫腦袋把中文想法寫成 H3 官方格式的提示詞
use super::{bad, blocking, ok, ApiResult, Body, Shared};
use crate::director::tx;
#[path = "film_origin.rs"]
mod film_origin;
use crate::h3;
use axum::extract::State;
use base64::Engine;
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use tokio_util::sync::CancellationToken;

/// 玩法牆的範本（resources\h3\templates.json）
const TEMPLATES: &str = include_str!("../../../resources/h3/templates.json");
/// 要雲端勾「H3 進階包」才有的玩法
pub const ADVANCED: &[&str] = &["swap", "vfx", "style", "live", "control"];
/// 生成頁一次最多出幾支
const MAX_COUNT: i64 = 4;
/// 影片台、片場自己指定支數：只防手滑多打一個零
const MAX_RUNS: i64 = 100;
/// 參考素材預設截到幾秒（官方建議每段參考 2～15 秒）；拍長片要用更長的原片、控制影片時由 max_secs 指定
const MAX_SECS: f64 = 15.0;

#[derive(Default)]
pub struct H3 {
    tasks: Mutex<HashMap<String, CancellationToken>>,
}

impl H3 {
    pub(crate) fn put(&self, id: &str, t: CancellationToken) {
        self.tasks.lock().unwrap_or_else(|e| e.into_inner()).insert(id.to_string(), t);
    }
    pub(crate) fn take(&self, id: &str) -> Option<CancellationToken> {
        self.tasks.lock().unwrap_or_else(|e| e.into_inner()).remove(id)
    }
    /// 這個工作的停止信號（不除名：停止要等背景工作自己收尾、除名）
    pub(crate) fn token(&self, id: &str) -> Option<CancellationToken> {
        self.tasks.lock().unwrap_or_else(|e| e.into_inner()).get(id).cloned()
    }
    /// 這個工作還在跑
    pub(crate) fn has(&self, id: &str) -> bool {
        self.tasks.lock().unwrap_or_else(|e| e.into_inner()).contains_key(id)
    }
    /// 有工作在跑（上傳素材、等雲端）：雲端閒置自動關機要算它在忙
    pub fn any_running(&self) -> bool {
        !self.tasks.lock().unwrap_or_else(|e| e.into_inner()).is_empty()
    }
}

fn emit(app: &Shared, task: &str, state: &str, msg: impl Into<String>, extra: Value) {
    let mut v = json!({"type": "h3", "task": task, "state": state, "msg": msg.into()});
    if let (Some(o), Some(e)) = (v.as_object_mut(), extra.as_object()) {
        for (k, x) in e {
            o.insert(k.clone(), x.clone());
        }
    }
    app.hub.send(v);
}

/// 雲端或 ComfyUI 的錯誤 → 白話（顯存不夠、模型沒裝）
pub fn friendly_error(e: &str) -> String {
    let l = e.to_lowercase();
    if l.contains("out of memory") || l.contains("outofmemory") || l.contains("allocation on device") {
        return format!("顯存不夠：改成「標準」或「快速」畫質、縮短秒數，或換 RTX PRO 6000 96GB 的卡（原始訊息：{}）", short(e));
    }
    if l.contains("value not in list") && l.contains("lora_name") {
        return format!("目前的 ComfyUI 找不到影片 LoRA，請重新整理並核對子資料夾與檔名（{}）", short(e));
    }
    if l.contains("value not in list") && (l.contains("h3") || l.contains("10eros") || l.contains("minimax")) {
        return format!("雲端或本機沒有這個 H3 模型或 LoRA：雲端的話到「雲端設定」勾 H3 影片包（進階玩法要勾 H3 進階包）再開機（原始訊息：{}）", short(e));
    }
    if l.contains("does not exist") && l.contains("class_type") || l.contains("node") && l.contains("not found") {
        return format!("缺 H3 需要的節點：雲端要勾 H3 影片包；本機的 ComfyUI 要更新到有 MiniMax H3 節點的版本（原始訊息：{}）", short(e));
    }
    e.to_string()
}

fn short(e: &str) -> String {
    e.chars().take(300).collect()
}

// ---------------------------------------------------------------- 素材
#[derive(Debug, PartialEq, Clone, Copy)]
pub enum Kind {
    Image,
    Video,
    Audio,
}

pub fn kind_of(name: &str) -> Option<Kind> {
    let ext = Path::new(name).extension()?.to_str()?.to_lowercase();
    match ext.as_str() {
        "png" | "jpg" | "jpeg" | "webp" => Some(Kind::Image),
        "mp4" | "webm" | "mov" | "mkv" | "m4v" | "gif" => Some(Kind::Video),
        "wav" | "mp3" | "flac" | "ogg" | "m4a" | "aac" | "opus" => Some(Kind::Audio),
        _ => None,
    }
}

/// 送出的素材名：只收 /api/h3/media 放進 input 的檔（h3_ 開頭、沒有路徑、認得的副檔名）
fn media_name_ok(n: &str) -> bool {
    n.starts_with("h3_") && !n.contains(['/', '\\']) && super::basename(n) == n && kind_of(n).is_some()
}

/// 生成頁「動起來」的首幀是 /api/to_input 放進 input 的一般圖名：複製成 h3_ 開頭的素材名（跟 /api/h3/media 一樣用內容雜湊），
/// 雲端上傳和名稱檢查才認得；已經是素材名就不動
fn adopt_first(input: &Path, p: &mut Map<String, Value>) -> Result<(), String> {
    let Some(n) = p.get("first").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).map(str::to_string) else { return Ok(()) };
    if media_name_ok(&n) {
        return Ok(());
    }
    if n.contains(['/', '\\']) || super::basename(&n) != n || kind_of(&n) != Some(Kind::Image) {
        return Err(format!("首幀圖名不對：{n}"));
    }
    let bytes = std::fs::read(input.join(&n)).map_err(|_| format!("首幀圖 {n} 不見了：重新按一次「動起來」"))?;
    let hash = Sha256::digest(&bytes).iter().take(6).map(|b| format!("{b:02x}")).collect::<String>();
    let ext = Path::new(&n).extension().and_then(|e| e.to_str()).unwrap_or("png").to_lowercase();
    let name = format!("h3_{hash}.{ext}");
    let dst = input.join(&name);
    if !dst.exists() {
        std::fs::write(&dst, &bytes).map_err(|e| format!("存素材失敗：{e}"))?;
    }
    p.insert("first".into(), json!(name));
    Ok(())
}

/// 轉檔的暫存檔：同一個資料夾、每次不同名（h3_xx.<亂數>.part.mp4），轉成功才改名成正式檔
fn part_path(dst: &Path) -> PathBuf {
    let stem = dst.file_stem().and_then(|s| s.to_str()).unwrap_or("h3");
    let ext = dst.extension().and_then(|s| s.to_str()).unwrap_or("bin");
    dst.with_file_name(format!("{stem}.{:x}.part.{ext}", super::api_director::random_seed()))
}

/// ffmpeg 正規化素材的參數：影片轉 24fps（H3 只認 24）、H.264＋AAC；聲音轉成 wav。max_secs＝截到幾秒，0＝不截
pub fn ffmpeg_args(src: &Path, dst: &Path, kind: Kind, max_secs: f64) -> Vec<String> {
    media_args(src, dst, kind, max_secs, None)
}
// Control guidance uses shape and timing only. A fixed local filter, never a client-supplied filtergraph.
enum Guide {
    Edges,
    Color(u32, u8),
}
impl Guide {
    fn parse(b: &Value, kind: Kind) -> Result<Option<Self>, String> {
        let edges = b["control_edges"].as_bool().unwrap_or(false);
        let color = &b["mask_color"];
        if !edges && color.is_null() {return Ok(None)}
        if kind != Kind::Video {return Err("取輪廓與取色遮罩需要影片".into())}
        if edges && !color.is_null() {return Err("輪廓和遮罩請分開處理".into())}
        if edges {return Ok(Some(Self::Edges))}
        let rgb = color["rgb"].as_u64().filter(|n| *n<=0xffffff).ok_or("請指定遮罩顏色")?;
        let range = color["range"].as_u64().filter(|n| (1..=40).contains(n)).ok_or("取色範圍應在 1～40%")?;
        Ok(Some(Self::Color(rgb as u32,range as u8)))
    }
    fn filter(&self) -> String {
        let op = match self {
            Self::Edges => "format=gray,edgedetect=low=0.12:high=0.28:mode=wires,lut=y=val*6,format=yuv420p".to_string(),
            Self::Color(rgb,tol) => format!("format=yuva444p,chromakey=0x{rgb:06x}:0.{tol:02}:0.016,alphaextract,negate,dilation"),
        };
        format!("scale=trunc(iw/2)*2:trunc(ih/2)*2,{op}")
    }
}
fn media_args(src: &Path, dst: &Path, kind: Kind, max_secs: f64, guide: Option<&Guide>) -> Vec<String> {
    // 只准讀本機檔（素材是使用者給的檔，不讓它帶 ffmpeg 去連別的網址）
    let mut a: Vec<String> =
        ["-y", "-hide_banner", "-loglevel", "error", "-protocol_whitelist", "file", "-i"].map(String::from).into_iter().chain([src.display().to_string()]).collect();
    if max_secs > 0.0 && kind != Kind::Image {
        a.extend(["-t".to_string(), format!("{max_secs}")]);
    }
    match (kind,guide) {
        (Kind::Video,Some(op)) => a.extend(
            ["-map", "0:v:0", "-an", "-r", "24", "-vf", &op.filter(),
             "-c:v", "libx264", "-preset", "veryfast", "-crf", "12", "-pix_fmt", "yuv420p", "-movflags", "+faststart"].map(String::from),
        ),
        (Kind::Video,None) => a.extend(
            ["-map", "0:v:0", "-map", "0:a:0?", "-r", "24", "-vf", "scale=trunc(iw/2)*2:trunc(ih/2)*2", "-c:v", "libx264", "-preset", "veryfast", "-crf", "18",
             "-pix_fmt", "yuv420p", "-c:a", "aac", "-b:a", "192k", "-movflags", "+faststart"]
                .map(String::from),
        ),
        (Kind::Audio,_) => a.extend(["-vn", "-ac", "2", "-ar", "48000"].map(String::from)),
        (Kind::Image,_) => {}
    }
    a.push(dst.display().to_string());
    a
}

fn run_tool(exe: &Path, args: &[String]) -> Result<String, String> {
    let mut c = std::process::Command::new(exe);
    c.args(args);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(0x0800_0000);
    }
    let out = c.output().map_err(|e| format!("執行 {} 失敗：{e}", exe.display()))?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).chars().take(400).collect());
    }
    Ok(String::from_utf8_lossy(&out.stdout).to_string())
}

/// ffprobe：(寬, 高, 秒數, 有沒有聲音)
fn probe(ffprobe: &Path, f: &Path) -> Result<(i64, i64, f64, bool, Option<u64>), String> {
    let out = run_tool(
        ffprobe,
        &["-v", "error", "-show_entries", "stream=codec_type,width,height,avg_frame_rate,nb_frames:format=duration", "-of", "json"].map(String::from).into_iter().chain([f.display().to_string()]).collect::<Vec<_>>(),
    )?;
    let v: Value = serde_json::from_str(&out).unwrap_or(Value::Null);
    let streams = v["streams"].as_array().cloned().unwrap_or_default();
    let vid = streams.iter().find(|s| s["codec_type"] == "video");
    let w = vid.and_then(|s| s["width"].as_i64()).unwrap_or(0);
    let h = vid.and_then(|s| s["height"].as_i64()).unwrap_or(0);
    let secs = tx(&v["format"]["duration"]).parse().unwrap_or(0.0);
    let audio = streams.iter().any(|s| s["codec_type"] == "audio");
    Ok((w, h, secs, audio, vid.and_then(film_origin::frames)))
}

/// 素材截到幾秒、檔名要加的尾巴。預設 15 秒的檔名不變；不同長度要分開存，不然會拿到別的長度的快取
fn media_cut(v: &Value) -> Result<(f64, String), String> {
    let Some(secs) = (match v {
        Value::Null => Some(MAX_SECS),
        _ => v.as_f64().filter(|x| x.is_finite() && (0.0..=86400.0).contains(x)),
    }) else {
        return Err("素材長度（max_secs）要是秒數，0＝整支".into());
    };
    Ok(match secs {
        x if x == MAX_SECS => (x, String::new()),
        x if x == 0.0 => (x, "_full".into()),
        x => (x, format!("_t{:.0}", x * 1000.0)),
    })
}

/// {gallery_id} 或 {file_name, data_b64}，選填 max_secs：素材放進 input（h3_<雜湊>.<副檔名>），回 {name, kind, w, h, secs, audio}
pub async fn media(State(app): State<Shared>, Body(b): Body) -> ApiResult {
    let (bytes, orig) = if let Some(id) = b.get("gallery_id").and_then(crate::py::int) {
        let r = app.db.image(id)?.ok_or_else(|| super::not_found("找不到這個圖庫項目"))?;
        let f = super::api_gallery::file_of(&app.paths, &r);
        let name = f.file_name().and_then(|n| n.to_str()).unwrap_or("").to_string();
        let data = tokio::fs::read(&f).await.map_err(|_| bad("這個圖庫項目的檔案已經不在硬碟上了"))?;
        (data, name)
    } else {
        let name = tx(&b["file_name"]);
        let data = base64::engine::general_purpose::STANDARD.decode(tx(&b["data_b64"]).as_bytes()).map_err(|_| bad("檔案內容讀不懂（base64 壞了）"))?;
        if data.is_empty() {
            return Err(bad("檔案是空的"));
        }
        (data, name)
    };
    let kind = kind_of(&orig).ok_or_else(|| bad(format!("不認得這種檔案：{orig}（圖：png、jpg、webp；影片：mp4、webm、mov；聲音：wav、mp3、flac、m4a）")))?;
    let guide = Guide::parse(&b,kind).map_err(bad)?;
    let edges = matches!(&guide,Some(Guide::Edges));
    let color = matches!(&guide,Some(Guide::Color(..)));
    let mut hash = Sha256::new();
    if let Some(op) = &guide {
        hash.update(b"PaintDeck-Tela-guide-v1\0");
        hash.update(op.filter());
        hash.update([0]);
    }
    hash.update(&bytes);
    let hash = hash.finalize().iter().take(6).map(|b| format!("{b:02x}")).collect::<String>();
    let ext = Path::new(&orig).extension().and_then(|e| e.to_str()).unwrap_or("bin").to_lowercase();
    let (max_secs, tail) = media_cut(&b["max_secs"]).map_err(bad)?;
    let restore = b["restore_film"] == true;
    if restore && (guide.is_some() || max_secs != 0. || kind == Kind::Image || !b["gallery_id"].is_null()) {
        return Err(bad("還原參考影音不能同時剪短、取輪廓或套用遮罩"));
    }
    let input = app.paths.input.clone();
    let tools = crate::studio::tools(&app.paths.data);
    let r = blocking(move || -> Result<Value, String> {
        std::fs::create_dir_all(&input).map_err(|e| e.to_string())?;
        if restore {
            let ffprobe = tools.ffprobe.as_deref().ok_or("還原參考影音需要 ffprobe")?;
            return film_origin::restore(&input, ffprobe, &orig, &bytes, kind);
        }
        if kind == Kind::Image {
            let name = format!("h3_{hash}.{ext}");
            let dst = input.join(&name);
            if !dst.exists() {
                std::fs::write(&dst, &bytes).map_err(|e| format!("存素材失敗：{e}"))?;
            }
            let (w, h) = image::image_dimensions(&dst).map_err(|e| format!("這張圖讀不懂：{e}"))?;
            return Ok(json!({"name": name, "kind": "image", "w": w, "h": h, "secs": 0, "audio": false}));
        }
        let ffmpeg = tools.ffmpeg.clone().ok_or("找不到 ffmpeg：到剪輯台按「下載剪輯工具」，或打開「安裝與修復」再按一次開始安裝")?;
        let ffprobe = tools.ffprobe.clone().ok_or("找不到 ffprobe")?;
        let (name, k) = if kind == Kind::Video { (format!("h3_{hash}{tail}.mp4"), "video") } else { (format!("h3_{hash}{tail}.wav"), "audio") };
        let dst = input.join(&name);
        if !dst.exists() {
            // 原檔、轉出來的檔都用各自的暫存名：同一個檔同時放兩格也不會互蓋；轉成功才改成正式檔名（失敗不留半截檔）
            let part = part_path(&dst);
            let src = part.with_extension(format!("src.{ext}"));
            std::fs::write(&src, &bytes).map_err(|e| format!("存素材失敗：{e}"))?;
            let args = if guide.is_some() { media_args(&src, &part, kind, max_secs, guide.as_ref()) } else { ffmpeg_args(&src, &part, kind, max_secs) };
            let res = run_tool(&ffmpeg, &args).and_then(|_| std::fs::rename(&part, &dst).map_err(|e| e.to_string()));
            let _ = std::fs::remove_file(&src);
            if let Err(e) = res {
                let _ = std::fs::remove_file(&part);
                return Err(format!("轉檔失敗：{e}"));
            }
        }
        let (w, h, secs, audio, frames) = probe(&ffprobe, &dst)?;
        // MiniMaxH3ReferenceToVideo 少於 5 格直接報錯
        if kind == Kind::Video && frames.map_or(secs * h3::FPS as f64 + 0.01 < 5.0, |n| n < 5) {
            return Err(format!("參考影片太短（{secs:.2} 秒）：H3 至少要 5 格（約 0.21 秒）"));
        }
        Ok(json!({"name": name, "kind": k, "w": w, "h": h, "secs": secs, "frames":frames, "audio": audio || kind == Kind::Audio, "control_edges": edges, "mask_color": color}))
    })
    .await
    .map_err(bad)?;
    ok(r)
}

/// params 裡用到的所有素材檔名（雲端要先上傳）
pub fn media_names(p: &Value) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    let mut add = |v: &Value| {
        if let Some(s) = v.as_str().map(str::trim).filter(|s| !s.is_empty()) {
            if !out.iter().any(|x| x == s) {
                out.push(s.to_string());
            }
        }
    };
    for k in ["first", "last", "source", "prev", "control2"] {
        add(&p[k]);
    }
    for k in ["images", "videos", "audios"] {
        for v in p["refs"][k].as_array().into_iter().flatten() {
            add(v);
        }
    }
    for k in p["keys"].as_array().into_iter().flatten() {
        add(&k["image"]);
    }
    for it in p["items"].as_array().into_iter().flatten() {
        add(&it["name"]);
    }
    // 節點覆寫換上的素材：一樣要檢查檔名、上傳到雲端
    if let Ok(patch) = h3::patch::Patch::from(p) {
        for n in patch.media() {
            add(&json!(n));
        }
    }
    out
}

/// 雲端要勾「H3 進階玩法」才有的東西：舊玩法看模式；素材板看有沒有用社群 LoRA（換角色、特效、換畫風、動態桌布）或骨架控制
pub fn needs_advanced(p: &Value) -> bool {
    let mode = mode_of(p);
    if mode != "board" {
        return ADVANCED.contains(&mode.as_str());
    }
    let items = p["items"].as_array().cloned().unwrap_or_default();
    !tx(&p["lora_mode"]).is_empty()
        || items.iter().any(|it| tx(&it["use"]) == "control" || (tx(&it["use"]) == "guide" && !tx(&it["lora"]).is_empty()))
}

// ---------------------------------------------------------------- 資訊
fn h3ish(n: &str) -> bool {
    let l = n.rsplit(['/', '\\']).next().unwrap_or(n).to_lowercase();
    if crate::families::family_from_name(&l)==crate::families::MMIMG || l.contains("h3_image") || l.contains("h3-image"){return false}
    l.contains("h3") || l.contains("10eros") || l.contains("minimax")
}

/// 本機沒指定模型時挑哪顆：10Eros w4a8（8GB 卡實測最快）→ GGUF → 其他 10Eros；都沒有＝None（用預設 int8）。
/// 只挑 10Eros：官方 fl2va 那類 w4a8 不一定每種玩法都能用（2026-10-30）
pub(super) fn pick_local_model(models: &[String]) -> Option<String> {
    let l = |m: &&String| m.to_lowercase();
    models
        .iter()
        .find(|m| h3ish(m) && l(m).contains("10eros") && l(m).contains("w4a8"))
        .or_else(|| models.iter().find(|m| h3ish(m) && l(m).ends_with(".gguf")))
        .or_else(|| models.iter().find(|m| h3ish(m) && l(m).contains("10eros") && l(m).ends_with(".safetensors")))
        .cloned()
}

// SelfLift 即使沒有 H3 放大權重也會列出 none 及其他家族的模型。
fn has_h3_upscaler(values:&[Value],want:&str)->bool{
    let files:Vec<_>=values.iter().filter_map(Value::as_str).map(String::from).collect();
    files.iter().any(|v|v==want)||crate::comfy::match_listed(want,&files).is_some()
}
/// 低顯存切塊的節點（ComfyUI-KJNodes 的 MiniMaxChunkFeedForward）在不在
pub(super) async fn local_chunk_node(app: &Shared) -> bool {
    // chunks 是 INT 欄位、沒有選項清單：看節點在不在就好
    app.comfy.object_info("MiniMaxChunkFeedForward").await.is_ok()
}

/// 兩段式切開編碼／生片需要的 ComfyUI 內建節點（SaveConditioning＋ConditioningLoader）在不在
async fn local_split_nodes(app: &Shared) -> bool {
    app.comfy.object_info("SaveConditioning").await.is_ok() && app.comfy.object_info("ConditioningLoader").await.is_ok()
}

/// 多圖參考兩段式需要的繪匣附帶節點（AnimaH3AddRefLatents）在不在
async fn local_ref_latents_node(app: &Shared) -> bool {
    app.comfy.object_info("AnimaH3AddRefLatents").await.is_ok()
}

/// 本機是否啟用兩段式切開：
/// - Off：一律不切
/// - On：檢查節點與玩法支援度，缺了直接報錯講原因
/// - Auto：低顯存模型（w4a8／GGUF）且本機有節點＋玩法支援時自動切開，避免 32GB 記憶體爆分頁檔
fn resolve_local_split(p: &Value, model: &str, has_split_nodes: bool, has_ref_latents: bool) -> Result<bool, String> {
    match h3::split_mode(p) {
        h3::SplitMode::Off => Ok(false),
        h3::SplitMode::On => {
            if !has_split_nodes {
                return Err("本機 ComfyUI 缺少 SaveConditioning／ConditioningLoader 節點，無法開啟兩段式切開：請更新 ComfyUI，或改為「關」".into());
            }
            if let Some(reason) = h3::split_block_reason(p, has_ref_latents).map_err(|e| e.0)? {
                return Err(format!("{reason}；請把「兩段式省記憶體」改為自動或關"));
            }
            Ok(true)
        }
        h3::SplitMode::Auto => {
            if !h3::low_vram_model(model) || !has_split_nodes {
                return Ok(false);
            }
            Ok(h3::split_block_reason(p, has_ref_latents).ok().flatten().is_none())
        }
    }
}

/// 切塊節點沒裝：自動切（沒指定）就改成不切，免得整張圖送出去才失敗；使用者自己開了就講清楚要裝什麼
fn fit_chunks(p: &mut Map<String, Value>, has_node: bool) -> Result<(), String> {
    if has_node {
        return Ok(());
    }
    if p.get("ff_chunks").and_then(Value::as_f64).is_some_and(|c| c >= 2.0) {
        return Err("「低顯存」切塊要裝 ComfyUI-KJNodes 節點（有 MiniMaxChunkFeedForward 的新版）：裝好重開 ComfyUI，或把「低顯存」改回自動".into());
    }
    p.insert("ff_chunks".into(), json!(1));
    Ok(())
}

/// 本機 ComfyUI 有沒有 H3 節點
async fn local_nodes(app: &Shared) -> bool {
    app.comfy.options("MiniMaxH3ReferenceToVideo", "ref_image_size").await.map(|v| !v.is_empty()).unwrap_or(false)
}

/// 清單裡哪些是 H3 的：檔名寫了 h3／10eros／minimax，或檔頭看得出是 H3（下載中心抓回來的常常檔名沒寫，2026-11-10）
fn keep_h3(names: Vec<String>, roots: &[PathBuf]) -> Vec<String> {
    names.into_iter().filter(|n| h3ish(n) || crate::families::is_h3_of(roots, n)).collect()
}

/// 本機的 H3 模型：一般檔＋GGUF 量化版（裝了 ComfyUI-GGUF 才有 UnetLoaderGGUF）
pub(super) async fn local_models(app: &Shared) -> Vec<String> {
    let mut v = app.comfy.options("UNETLoader", "unet_name").await.unwrap_or_default();
    v.extend(app.comfy.options("UnetLoaderGGUF", "unet_name").await.unwrap_or_default());
    let names: Vec<String> = v.into_iter().filter_map(|x| x.as_str().map(str::to_owned)).collect();
    let roots = app.paths.unet_roots();
    blocking(move || keep_h3(names, &roots)).await
}

/// 本機 LoRA 裡 H3 的（H3 影片台的 LoRA 選單只列這些）
async fn local_h3_loras(app: &Shared, all: &[String]) -> Vec<String> {
    let (names, roots) = (all.to_vec(), app.paths.lora_roots());
    blocking(move || keep_h3(names, &roots)).await
}

/// 本機 ComfyUI 載得到的檔（主模型含 GGUF、文字編碼器、VAE）
pub(super) struct LocalFiles {
    pub unets: Vec<String>,
    pub clips: Vec<String>,
    pub vaes: Vec<String>,
}

/// 這次要用到的檔（主模型、文字編碼器、影像 VAE、聲音 VAE），沒指定的用預設
pub(super) struct Needs {
    pub model: String,
    pub te: String,
    pub vae: String,
    pub avae: String,
}

impl Needs {
    pub fn of(p: &Value, model: &str) -> Result<Needs, String> {
        Ok(Needs {
            model: model.to_string(),
            te: h3::te_name(&p["te"])?.unwrap_or(h3::TE).to_string(),
            vae: h3::file_or(p, "vae", h3::VAE)?.to_string(),
            avae: h3::file_or(p, "audio_vae", h3::AVAE)?.to_string(),
        })
    }
}

/// H3 本機要的檔缺哪些：空的＝都有
pub(super) fn local_missing(have: &LocalFiles, want: &Needs) -> Vec<String> {
    let need = [(&have.unets, want.model.as_str()), (&have.clips, &want.te), (&have.vaes, &want.vae), (&have.vaes, &want.avae)];
    need.into_iter().filter(|(v,n)| {
        !v.iter().any(|x|x==n) && crate::comfy::match_listed(n,v).is_none()
            && !matches!(crate::comfy::pick_alternative(n,v),Ok(Some(_)))
    }).map(|(_,n)|n.to_string()).collect()
}

pub(super) async fn local_files(app: &Shared) -> LocalFiles {
    let names = |v: Vec<Value>| v.into_iter().filter_map(|x| x.as_str().map(str::to_owned)).collect::<Vec<_>>();
    let opt = |n: &'static str, f: &'static str| async move { names(app.comfy.options(n, f).await.unwrap_or_default()) };
    let mut unets = opt("UNETLoader", "unet_name").await;
    unets.extend(opt("UnetLoaderGGUF", "unet_name").await);
    let mut clips = opt("CLIPLoader", "clip_name").await;
    clips.extend(opt("CLIPLoaderGGUF", "clip_name").await);
    LocalFiles { unets, clips, vaes: opt("VAELoader", "vae_name").await }
}

/// 送到本機前先查檔：缺了就直接講缺哪個、去哪補，不要送出去才拿到 ComfyUI 的「Value not in list」
pub(super) async fn check_local_files(app: &Shared, want: &Needs) -> Result<(), String> {
    let miss = local_missing(&local_files(app).await, want);
    if miss.is_empty() {
        return Ok(());
    }
    Err(format!(
        "本機缺 H3 影片要用的檔：{}。到「設定 → 安裝與修復」的安裝精靈勾「H3 影片（本機，選配）」下載，或改用雲端",
        miss.join("、")
    ))
}

/// 取樣器、排程器照這台 ComfyUI 的清單核對：兩段式要等第一段編碼跑完才輪到取樣，填錯名字先講才不會白等
pub(super) async fn check_choices(app: &Shared, p: &Value) -> Result<(), String> {
    for (key, what, node, field) in [("sampler", "取樣器", "KSamplerSelect", "sampler_name"), ("scheduler", "排程器", "BasicScheduler", "scheduler")] {
        let want = tx(&p[key]);
        if want.trim().is_empty() {
            continue;
        }
        // 讀不到清單就不擋，讓 ComfyUI 自己驗
        let have = app.comfy.options(node, field).await.unwrap_or_default();
        if !have.is_empty() && !have.iter().any(|v| v == want.trim()) {
            let names: Vec<&str> = have.iter().filter_map(Value::as_str).collect();
            return Err(format!("本機 ComfyUI 沒有{what}「{}」。可用的：{}", want.trim(), names.join("、")));
        }
    }
    Ok(())
}

/// 生成頁的比例 → H3 的比例選項（挑最接近的）
fn aspect_of(p: &Map<String, Value>) -> &'static str {
    let n = |k: &str| p.get(k).and_then(Value::as_f64).filter(|x| *x > 0.0);
    let Some(r) = n("width").zip(n("height")).map(|(w, h)| w / h) else { return "16:9" };
    [("16:9", 16.0 / 9.0), ("9:16", 9.0 / 16.0), ("1:1", 1.0), ("4:3", 4.0 / 3.0), ("3:4", 3.0 / 4.0), ("21:9", 21.0 / 9.0)]
        .into_iter()
        .min_by(|a, b| (a.1 - r).abs().total_cmp(&(b.1 - r).abs()))
        .map(|a| a.0)
        .unwrap_or("16:9")
}

/// 生成頁「動起來」選了 H3（video_engine "h3"）：生成頁的參數換成 H3 的。
/// 有首幀＝圖生影片、沒有＝文生影片；480p＝快速、其他＝高畫質；提示詞沒照 H3 格式就包成一個鏡頭；
/// 沒指定 h3_model 時挑本機最省顯存的（pick_local_model：10Eros w4a8 → GGUF）
pub fn from_gen(p: &Map<String, Value>, local_models: &[String]) -> Result<Value, String> {
    let s = |k: &str| p.get(k).and_then(Value::as_str).unwrap_or("").trim().to_string();
    let raw = s("prompt");
    if raw.is_empty() {
        return Err("請寫動作和聲音的描述".into());
    }
    let prompt = if raw.contains("integrated_multimodal_description") {
        raw
    } else {
        format!("integrated_multimodal_description: [Shot 1] {raw}\n\noverall_soundscape: natural sounds that match the scene.\n\nnon_diegetic_music: N/A")
    };
    let first = s("init_image");
    if first.contains(['/', '\\']) || first.contains("..") {
        return Err(format!("首幀圖名稱不對：{first}"));
    }
    let model = match s("h3_model") {
        m if !m.is_empty() => m,
        _ => pick_local_model(local_models).unwrap_or_else(|| h3::MODEL.to_string()),
    };
    let mut h = json!({
        "h3_mode": if first.is_empty() { "t2v" } else { "i2v" },
        "prompt": prompt,
        "seconds": p.get("video_seconds").and_then(Value::as_f64).unwrap_or(5.0).clamp(1.0, 15.0),
        "quality": if s("video_res") == "480p" { "fast" } else { "high" },
        "aspect": aspect_of(p),
        "model": model,
        "steps": 8, "sampler": "res_multistep", "scheduler": "simple",
        "seed": p.get("seed").and_then(crate::py::int).filter(|x| *x >= 0).unwrap_or_else(super::api_director::random_seed),
        "mode": "video", "video_engine": "h3", "save_last": true, "idea": s("idea"),
    });
    if !first.is_empty() {
        h["first"] = json!(first);
    }
    if let Some(te) = p.get("te") {
        h["te"] = json!(h3::te_name(te)?);
    }
    if let Some(d) = p.get("director") {
        h["director"] = d.clone();
    }
    Ok(h)
}

/// 雲端能不能跑 H3：開好了、而且裝了 H3 影片包
pub(super) fn cloud_ready(packs: Option<super::api_cloud::Packs>) -> Result<super::api_cloud::Packs, String> {
    let packs = packs.ok_or("雲端還沒開好：按「開雲端」，等燈號變綠")?;
    if !packs.h3 {
        return Err("雲端這台沒裝 H3 影片包：關機後到雲端設定勾「H3 影片」再開".into());
    }
    Ok(packs)
}

pub(super) async fn cloud_files(app: &Shared, model: &str, te: &Value) -> Result<(String, String), String> {
    let model = if model.is_empty() || model == h3::MODEL {
        let names = super::api_cloud::remote_options(app, "UNETLoader", "unet_name").await;
        h3::pick_cloud_model(&names).ok_or("讀不到雲端的 H3 影片模型，請確認連線和模型下載是否完成")?.to_owned()
    } else {
        model.to_owned()
    };
    let te = match h3::te_name(te)? {
        Some(name) => name.to_owned(),
        None => {
            let names = super::api_cloud::remote_options(app, "CLIPLoader", "clip_name").await;
            h3::pick_cloud_te(&names).ok_or("讀不到雲端的 H3 文字編碼器，請確認連線並下載 qwen3vl_32b_minimax_h3 文字編碼器")?.to_owned()
        }
    };
    Ok((model, te))
}

async fn set_cloud_files(app: &Shared, p: &mut Map<String, Value>) -> Result<(), String> {
    let (model, te) = cloud_files(app, p.get("model").and_then(Value::as_str).unwrap_or("").trim(), p.get("te").unwrap_or(&Value::Null)).await?;
    p.insert("model".into(), json!(model));
    p.insert("te".into(), json!(te));
    Ok(())
}

/// 導演台選雲端：生成頁格式的參數換成 H3、上傳首幀、在雲端跑一支，跑完才回來 → (任務 id, 圖庫編號)。
/// 最後一格（_poster/<poster>-last）跟成品一起下載回本機的 _poster
pub(super) async fn cloud_one(app: &Shared, gen: &Map<String, Value>, token: &CancellationToken, on_status: &(dyn Fn(String) + Send + Sync)) -> Result<(String, Vec<i64>), String> {
    cloud_ready(app.agent.cloud.live_packs())?;
    app.agent.cloud.touch();
    let Value::Object(mut h) = from_gen(gen, &[])? else { return Err("送來的資料格式不對".into()) };
    set_cloud_files(app, &mut h).await?;
    fit_chunks(&mut h, super::api_cloud::remote_has_node(app, "MiniMaxChunkFeedForward").await)?;
    let p = one(&Value::Object(h), 0);
    for n in media_names(&p) {
        on_status(format!("上傳素材 {n}…"));
        super::api_cloud::upload_input(app, &app.paths.input.join(&n)).await?;
    }
    let (q, input) = (p.clone(), app.paths.input.clone());
    let (nodes, info) = blocking(move || h3::build(&q, &input, 0)).await.map_err(|e| e.0)?;
    let mut params = p.clone();
    params["seed"] = info["seed"].clone();
    params["prompt_resolved"] = info["prompt"].clone();
    super::api_cloud::run_graph(app, nodes, &params, &info, token, on_status).await
}

/// 生成頁送來的 H3 影片：換成 H3 參數，排進本機 ComfyUI；回傳跟生成頁一樣的 [{job, seed}]
pub async fn submit_from_gen(app: &Shared, p: &Map<String, Value>, count: i64) -> Result<Vec<Value>, super::ApiError> {
    if !app.comfy.live().online {
        return Err(bad("ComfyUI 沒有連線。解法：重新開啟「繪匣 PaintDeck」。"));
    }
    if !local_nodes(app).await {
        return Err(bad("本機的 ComfyUI 沒有 MiniMax H3 節點：更新 ComfyUI，或在 H3 影片台改用雲端"));
    }
    let models = local_models(app).await;
    let mut h = from_gen(p, &models).map_err(bad)?;
    if let Some(o) = h.as_object_mut() {
        fit_chunks(o, local_chunk_node(app).await).map_err(bad)?;
    }
    let m = h["model"].as_str().unwrap_or("").to_string();
    check_local_files(app, &Needs::of(&h, &m).map_err(bad)?).await.map_err(bad)?;
    {
        let (hh, input) = (h.clone(), app.paths.input.clone());
        blocking(move || h3::build(&hh, &input, 0)).await.map_err(|e| bad(e.0))?;
    }
    let r = run_local(app, &h, count.clamp(1, MAX_COUNT)).await.map_err(bad)?;
    let seed = h["seed"].as_i64().unwrap_or(0);
    Ok(r["jobs"].as_array().into_iter().flatten().enumerate().map(|(i, j)| json!({"job": j, "seed": seed + i as i64})).collect())
}

pub async fn info(State(app): State<Shared>) -> ApiResult {
    let templates: Value = serde_json::from_str(TEMPLATES).unwrap_or(json!([]));
    let live = app.agent.cloud.live_packs();
    let (cloud_models, cloud_loras, cloud_selflift) = if live.is_some_and(|p| p.h3) {
        (
            [
                super::api_cloud::remote_options(&app, "UNETLoader", "unet_name").await,
                super::api_cloud::remote_options(&app, "UnetLoaderGGUF", "unet_name").await,
            ]
            .concat()
            .into_iter()
            .filter(|n| h3ish(n))
            .collect::<Vec<_>>(),
            super::api_cloud::remote_options(&app, "LoraLoaderModelOnly", "lora_name").await,
            super::api_cloud::remote_options(&app, "SelfLiftH3Sampler", "upscaler_model").await.iter().any(|s|s==h3::UPSCALER),
        )
    } else {
        (vec![], vec![], false)
    };
    let online = app.comfy.live().online;
    let names = |v: Vec<Value>| v.into_iter().filter_map(|x| x.as_str().map(str::to_owned)).collect::<Vec<_>>();
    let local_hq = online && app.comfy.options("MinimaxH3LatentUpscaler3D","model_name").await.is_ok_and(|v|has_h3_upscaler(&v,h3::UPSCALER));
    let (local_nodes, local_models, local_loras, local_h3_loras, local_selflift) = if online {
        let nodes = local_nodes(&app).await;
        let models = local_models(&app).await;
        let loras = names(app.comfy.options("LoraLoaderModelOnly", "lora_name").await.unwrap_or_default());
        let h3_loras = local_h3_loras(&app, &loras).await;
        // 「SelfLift 兩段取樣」要裝 SelfLiftH3Sampler 自訂節點
        let selflift = app.comfy.options("SelfLiftH3Sampler", "upscaler_model").await.is_ok_and(|v|has_h3_upscaler(&v,h3::UPSCALER));
        (nodes, models, loras, h3_loras, selflift)
    } else {
        (false, vec![], vec![], vec![], false)
    };
    let local_chunk = online && local_chunk_node(&app).await;
    let local_split = online && local_split_nodes(&app).await;
    let local_pick = pick_local_model(&local_models);
    let motion = online && app.comfy.object_info("ImageBatch").await.is_ok()
        && app.comfy.object_info("TrimAudioDuration").await.is_ok()
        && app.comfy.object_info("ImageFromBatch").await.is_ok()
        && app.comfy.object_info("MiniMaxH3AddGuide").await.is_ok();
    let ref_latents = online && local_ref_latents_node(&app).await;
    let choices = if online { local_choices(&app).await } else { json!({}) };
    ok(json!({
        "templates": templates,
        "modes": h3::MODES,
        "advanced": ADVANCED,
        "cloud": app.agent.cloud.status(),
        "cloud_packs": live.map(|p| p.to_value()),
        "cloud_models": cloud_models,
        "cloud_loras": cloud_loras,
        "cloud_selflift": cloud_selflift,
        "local": {"online": online, "nodes": local_nodes, "models": local_models, "loras": local_loras, "h3_loras": local_h3_loras, "selflift": local_selflift, "two_pass":local_hq,
                  "motion_native": motion, "motion_end": motion, "motion_frames": if motion { h3::CONTINUE_FRAMES } else { 0 }, "ref_latents": ref_latents,
                  "chunk": local_chunk, "split_encode": local_split, "pick": local_pick, "choices": choices},
        "defaults": {"model": h3::MODEL, "official_ref2va": h3::OFFICIAL_REF2VA, "steps": 8, "sampler": "res_multistep", "scheduler": "simple",
                     "seconds": 5, "quality": "std", "aspect": "16:9", "mode_loras": h3::MODE_LORAS.iter().map(|(m, f, t)| json!({"mode": m, "file": f, "trigger": t})).collect::<Vec<_>>()},
    }))
}

/// 本機 ComfyUI 現在能選的東西（全部讀 /object_info，不寫死）和節點自己的上限，給畫面做選單
async fn local_choices(app: &Shared) -> Value {
    let list = |node: &'static str, field: &'static str| async move { app.comfy.options(node, field).await.unwrap_or_default() };
    let mut encoders = list("CLIPLoader", "clip_name").await;
    encoders.extend(list("CLIPLoaderGGUF", "clip_name").await.into_iter().filter(|v| v.as_str().is_some_and(|n| n.to_lowercase().ends_with(".gguf"))));
    let mut upscalers = list("SelfLiftH3Sampler", "upscaler_model").await;
    for v in list("MinimaxH3LatentUpscaler3D", "model_name").await {
        if !upscalers.contains(&v) {
            upscalers.push(v);
        }
    }
    let attention = list("ModelAttentionBackend", "attention").await;
    let sparse = app.comfy.object_info("BlockSparseAttention").await.is_ok();
    let length = app.comfy.object_info("MiniMaxH3ImageToVideo").await.map(|v| v["input"]["required"]["length"][1]["max"].clone()).unwrap_or(Value::Null);
    json!({
        "samplers": list("KSamplerSelect", "sampler_name").await, "schedulers": list("BasicScheduler", "scheduler").await,
        "vaes": list("VAELoader", "vae_name").await, "text_encoders": encoders, "upscalers": upscalers,
        "attention_backends": attention, "sparse_attention": sparse,
        "limits": {"size_step": 32, "size_min": 32, "size_max": 16384, "frame_step": 17, "frame_base": 5, "frames_max": length, "trained_frames": h3::TRAINED_FRAMES,
                   "fps": h3::FPS, "images": h3::MAX_IMAGES, "videos": h3::MAX_VIDEOS, "audios": h3::MAX_AUDIOS},
    })
}

// ---------------------------------------------------------------- 送出
fn mode_of(p: &Value) -> String {
    match tx(&p["h3_mode"]).as_str() {
        "" => "t2v".into(),
        m => m.to_string(),
    }
}

/// 送來的 H3 參數：H3 影片台送 params（原樣用）；生成頁「動起來」選雲端送 gen（生成頁的參數，照 from_gen 換成 H3 的）
pub(super) fn params_of(b: &Value, local_models: &[String]) -> Result<Map<String, Value>, String> {
    if let Some(Value::Object(g)) = b.get("gen") {
        return match from_gen(g, local_models)? {
            Value::Object(m) => Ok(m),
            _ => Err("送來的資料格式不對".into()),
        };
    }
    match b.get("params") {
        Some(Value::Object(p)) => Ok(p.clone()),
        _ => Err("送來的資料格式不對：缺少 params".into()),
    }
}

/// 工作台只讀檢視。沿用 H3 組圖器，不建立 task、不寫檔、不向 ComfyUI 排程。
pub async fn preview_graph(State(app): State<Shared>, Body(b): Body) -> ApiResult {
    let input = app.paths.input.clone();
    let mut p = b["params"].clone();
    if p["h3_mode"] != "board" || p["prompt"].as_str().is_none_or(|v| v.len() > 200_000) {
        return Err(bad("僅支援工作台單鏡拍攝單"));
    }
    let items = p["items"].as_array().ok_or_else(|| bad("缺少素材清單"))?;
    if items.len() > 512 || media_names(&p).iter().any(|n| !media_name_ok(n) || !crate::h3chain::file_ok(n))
        || items.iter().any(|item| item["kind"] == "image" && kind_of(item["name"].as_str().unwrap_or("")) != Some(Kind::Image)) {
        return Err(bad("素材必須是已匯入的 H3 素材"));
    }
    if p["seed"].as_i64().is_none_or(|seed| seed < 0) {
        p["seed"] = json!(0);
    }
    let split = p["split_encode"] == "on" || p["split_encode"] == true;
    let refs = b["ref_latents"] != false;
    let graph = blocking(move || -> Result<Value, String> {
        if split {
            let g = h3::build_split(&p, &input, 0, "preview", refs).map_err(|e| e.0)?;
            let names = [h3::patch::describe(&g.encode_nodes, &g.encode_titles), h3::patch::describe(&g.sample_nodes, &g.sample_titles)];
            Ok(json!({"stages":[g.encode_nodes,g.sample_nodes],"info":g.info,"nodes":names}))
        } else {
            let g = h3::build_titled(&p, &input, 0).map_err(|e| e.0)?;
            let names = h3::patch::describe(&g.nodes, &g.titles);
            Ok(json!({"stages":[g.nodes],"info":g.info,"nodes":[names]}))
        }
    }).await.map_err(bad)?;
    ok(graph)
}

/// {params | gen, count, where: "cloud"|"local"|"runninghub"} → {task}；背景跑，進度：{"type":"h3","task","state":"queued|running|done|queued_local|error|stopped","msg", "ids"?/"jobs"?}
pub async fn generate(State(app): State<Shared>, Body(b): Body) -> ApiResult {
    // RunningHub：整份節點圖丟上去跑（api_runninghub），不用開雲端機器
    let rhub = b["where"] == "runninghub";
    let cloud = b["where"] != "local" && !rhub;
    // 生成頁的參數換 H3 的時候，本機才照本機有的模型挑；雲端稍後查遠端清單
    let picks = if b.get("gen").is_some() && !cloud && !rhub { local_models(&app).await } else { vec![] };
    let mut p = params_of(&b, &picks).map_err(bad)?;
    if b.get("gen").is_some() {
        let input = app.paths.input.clone();
        p = blocking(move || adopt_first(&input, &mut p).map(|_| p)).await.map_err(bad)?;
    }
    let count = b.get("count").and_then(crate::py::int).unwrap_or(1).clamp(1, if b.get("gen").is_some() { MAX_COUNT } else { MAX_RUNS });
    if p.get("seed").and_then(crate::py::int).is_none_or(|s| s < 0) {
        p.insert("seed".into(), json!(super::api_director::random_seed()));
    }
    p.insert("mode".into(), json!("video"));
    p.insert("video_engine".into(), json!("h3"));
    p.insert("save_last".into(), json!(true));
    // 相簿：放在最外層或 params 裡都收（名字或編號），存進圖庫時放進那本
    if let Some(a) = b.get("album").filter(|a| !a.is_null()) {
        p.insert("album".into(), a.clone());
    }
    super::api_gallery::resolve_album(&app, &mut p)?;
    // 先驗素材檔名（防路徑穿越）：還沒連雲端就擋掉
    let names = media_names(&Value::Object(p.clone()));
    if let Some(n) = names.iter().find(|n| !media_name_ok(n)) {
        return Err(bad(format!("素材名稱不對：{n}（素材要從格子放，不能手填路徑）")));
    }
    // 本機沒指定模型：挑最省顯存的；切塊節點（KJNodes）沒裝就不切（2026-10-30）
    let has_chunk_node = if rhub {
        false
    } else if cloud {
        cloud_ready(app.agent.cloud.live_packs()).map_err(bad)?;
        set_cloud_files(&app, &mut p).await.map_err(bad)?;
        super::api_cloud::remote_has_node(&app, "MiniMaxChunkFeedForward").await
    } else {
        if p.get("model").and_then(Value::as_str).unwrap_or("").is_empty() {
            if let Some(m) = pick_local_model(&local_models(&app).await) {
                p.insert("model".into(), json!(m));
            }
        }
        local_chunk_node(&app).await
    };
    if !cloud&&!rhub {
        for (key,node,field) in [("selflift","SelfLiftH3Sampler","upscaler_model"),("two_pass","MinimaxH3LatentUpscaler3D","model_name")] {
            if !crate::py::truthy(p.get(key)){continue}
            let choices=app.comfy.options(node,field).await.map_err(|_|bad(format!("本機未載入 {node}，請先關閉這項加速或高畫質二采；不需重裝 H3 主模型")))?;
            let want=tx(&p.get("upscaler").cloned().unwrap_or_default());
            let want=if want.trim().is_empty(){h3::UPSCALER}else{want.trim()};
            if !has_h3_upscaler(&choices,want){return Err(bad(format!("本機 {node} 缺少放大權重 models/latent_upscale_models/{want}，可先關閉這個選項")))}
        }
    }
    fit_chunks(&mut p, has_chunk_node).map_err(bad)?;
    let p = Value::Object(p);
    let mode = mode_of(&p);
    let refmods = crate::refmod::names_of(&p).map_err(bad)?;
    // 先組一次：參數錯了直接回錯誤，不用等背景。節點覆寫要看最後送哪一種圖（兩段式的節點不一樣），留到下面再驗
    {
        let (mut pp, input) = (p.clone(), app.paths.input.clone());
        if let Some(o) = pp.as_object_mut() {
            o.remove("overrides");
            o.remove("disable");
        }
        blocking(move || h3::build(&pp, &input, 0)).await.map_err(|e| bad(e.0))?;
    }
    for n in &names {
        if !app.paths.input.join(n).is_file() {
            return Err(bad(format!("素材 {n} 不見了：重新放一次")));
        }
    }
    let refmod_files = super::api_refmod::asset_files(&app, &refmods).map_err(bad)?;
    let mut local_split = false;
    let mut local_has_ref_latents = false;
    if rhub {
        super::api_runninghub::ready(&app).map_err(bad)?;
        if !refmods.is_empty() {
            return Err(bad("RunningHub 上沒有生圖站的 RefMod 檔：取消「用 RefMod 鎖臉」再送，或改用雲端顯卡"));
        }
    } else if cloud {
        let packs = cloud_ready(app.agent.cloud.live_packs()).map_err(bad)?;
        if needs_advanced(&p) && !packs.h3x {
            return Err(bad("這個玩法要「H3 進階包」：關機後到雲端設定勾「H3 進階玩法」再開"));
        }
    } else {
        if !app.comfy.live().online {
            return Err(bad("本機的 ComfyUI 沒有連線"));
        }
        let ok_nodes = app.comfy.options("MiniMaxH3ReferenceToVideo", "ref_image_size").await.map(|v| !v.is_empty()).unwrap_or(false);
        if !ok_nodes {
            return Err(bad("本機的 ComfyUI 沒有 MiniMax H3 節點：更新 ComfyUI，或改用雲端"));
        }
        let model = match p["model"].as_str().unwrap_or("") {
            "" => h3::MODEL,
            m => m,
        };
        check_local_files(&app, &Needs::of(&p, model).map_err(bad)?).await.map_err(bad)?;
        check_choices(&app, &p).await.map_err(bad)?;
        super::api_refmod::ensure_local(&app, &refmods).await.map_err(bad)?;
        let has_split_nodes = local_split_nodes(&app).await;
        local_has_ref_latents = local_ref_latents_node(&app).await;
        local_split = resolve_local_split(&p, model, has_split_nodes, local_has_ref_latents).map_err(bad)?;
    }
    let checked = {
        let (pp, input, has_ref) = (p.clone(), app.paths.input.clone(), local_has_ref_latents);
        blocking(move || if local_split { h3::build_split(&pp, &input, 0, "check", has_ref).map(|s| s.info) } else { h3::build(&pp, &input, 0).map(|g| g.1) }).await.map_err(|e| bad(e.0))?
    };
    let task = format!("h3-{:x}", super::api_director::random_seed());
    let token = CancellationToken::new();
    if cloud {
        // 從現在起算在用（閒置自動關機也會看 app.h3 有沒有工作）
        app.agent.cloud.touch();
    }
    app.h3.put(&task, token.clone());
    let init_msg = if cloud || rhub {
        "準備上傳素材…"
    } else if local_split {
        "兩段式省記憶體：準備第 1／2 段編碼…"
    } else {
        "送到本機 ComfyUI…"
    };
    emit(&app, &task, "queued", init_msg, json!({"count": count, "mode": mode}));
    let (a, t) = (app.clone(), task.clone());
    crate::diagnostics::spawn(async move {
        let r = if rhub {
            run_rh(&a, &t, &p, count, &token).await
        } else if cloud {
            run_cloud(&a, &t, &p, count, &names, &refmod_files, &token).await
        } else if local_split {
            run_local_split(&a, &t, &p, count, local_has_ref_latents, &token).await
        } else {
            run_local(&a, &p, count).await
        };
        a.h3.take(&t);
        match r {
            Ok(extra) if cloud || rhub => emit(&a, &t, "done", "完成", extra),
            // 本機只是排進 ComfyUI 的佇列：進度、停止都在右上角的任務面板（網頁顯示「已排入」、不給停止鍵）
            Ok(extra) => emit(&a, &t, "queued_local", "已排進本機 ComfyUI：進度和停止在右上角的任務面板", extra),
            Err(e) if token.is_cancelled() => emit(&a, &t, "stopped", e, json!({})),
            Err(e) => emit(&a, &t, "error", friendly_error(&e), json!({})),
        }
    });
    let mut reply = json!({"ok": true, "task": task});
    if checked["warnings"].is_array() {
        reply["warnings"] = checked["warnings"].clone();
    }
    ok(reply)
}

fn one(p: &Value, i: i64) -> Value {
    let mut pp = p.clone();
    pp["poster"] = json!(format!("{:016x}", super::api_director::random_seed() as u64 ^ (i as u64) << 48));
    pp
}

async fn run_cloud(app: &Shared, task: &str, p: &Value, count: i64, names: &[String], refmods: &[(String, std::path::PathBuf)], token: &CancellationToken) -> Result<Value, String> {
    for (k, n) in names.iter().enumerate() {
        if token.is_cancelled() {
            return Err("已停止".into());
        }
        emit(app, task, "running", format!("上傳素材 {}／{}…", k + 1, names.len()), json!({}));
        super::api_cloud::upload_input(app, &app.paths.input.join(n)).await?;
    }
    super::api_cloud::upload_refmods(app, refmods, &|m| emit(app, task, "running", m, json!({}))).await?;
    let mut ids: Vec<i64> = vec![];
    for i in 0..count {
        let pp = one(p, i);
        let (q, input) = (pp.clone(), app.paths.input.clone());
        let (nodes, info) = blocking(move || h3::build(&q, &input, i)).await.map_err(|e| e.0)?;
        let mut params = pp.clone();
        params["seed"] = info["seed"].clone();
        params["prompt_resolved"] = info["prompt"].clone();
        let label = if count > 1 { format!("第 {}／{count} 支：", i + 1) } else { String::new() };
        let (a, t) = (app.clone(), task.to_string());
        let status = move |m: String| emit(&a, &t, "running", format!("{label}{m}"), json!({}));
        let (_, got) = super::api_cloud::run_graph(app, nodes, &params, &info, token, &status).await?;
        ids.extend(got);
        emit(app, task, "running", format!("已完成 {}／{count} 支", i + 1), json!({"ids": ids}));
    }
    Ok(json!({"ids": ids}))
}

/// RunningHub：每支各自一個任務（素材每支都重傳，RunningHub 的上傳不保證留著）
async fn run_rh(app: &Shared, task: &str, p: &Value, count: i64, token: &CancellationToken) -> Result<Value, String> {
    let mut ids: Vec<i64> = vec![];
    for i in 0..count {
        let mut pp = one(p, i);
        crate::runninghub::h3_defaults(&mut pp);
        let (q, input) = (pp.clone(), app.paths.input.clone());
        let (nodes, info) = blocking(move || h3::build(&q, &input, i)).await.map_err(|e| e.0)?;
        let mut params = pp.clone();
        params["seed"] = info["seed"].clone();
        params["prompt_resolved"] = info["prompt"].clone();
        params["runninghub"] = json!(true);
        let label = if count > 1 { format!("第 {}／{count} 支：", i + 1) } else { String::new() };
        let (a, t) = (app.clone(), task.to_string());
        let status = move |m: String| emit(&a, &t, "running", format!("{label}{m}"), json!({}));
        let (_, got) = super::api_runninghub::run_graph(app, nodes, &params, &info, token, &status).await?;
        ids.extend(got);
        emit(app, task, "running", format!("已完成 {}／{count} 支", i + 1), json!({"ids": ids}));
    }
    Ok(json!({"ids": ids}))
}

async fn run_local(app: &Shared, p: &Value, count: i64) -> Result<Value, String> {
    app.pe.release_for_generation().await?;
    // H3 模型＋文字編碼器很大：先清掉上一個任務留下的模型
    let _ = app.comfy.post("/free", &json!({"unload_models": true, "free_memory": true})).await;
    let mut jobs: Vec<String> = vec![];
    for i in 0..count {
        let pp = one(p, i);
        let (q, input) = (pp.clone(), app.paths.input.clone());
        let (nodes, info) = blocking(move || h3::build(&q, &input, i)).await.map_err(|e| e.0)?;
        let mut params = pp.clone();
        params["seed"] = info["seed"].clone();
        params["prompt_resolved"] = info["prompt"].clone();
        let pid = app.comfy.submit(&Value::Object(nodes), &json!({"anima_params": params})).await.map_err(|e| e.0)?;
        app.db.add_job(&pid, &params, &info).map_err(|e| e.to_string())?;
        app.comfy.sync_job(&pid).await;
        jobs.push(pid);
    }
    *app.last_family.lock().unwrap_or_else(|e| e.into_inner()) = "h3".into();
    Ok(json!({"jobs": jobs}))
}

/// 清理超過兩小時未刪的兩段式暫存條件檔（避免 Windows mmap 鎖定殘留累積）
fn sweep_stale_conds(emb_dir: &Path) {
    let Ok(rd) = std::fs::read_dir(emb_dir) else { return };
    let cutoff = std::time::SystemTime::now().checked_sub(std::time::Duration::from_secs(7200));
    for entry in rd.flatten() {
        let name = entry.file_name();
        let Some(s) = name.to_str() else { continue };
        if !s.starts_with("anima_h3_cond_") || !s.ends_with(".safetensors") {
            continue;
        }
        let old = entry.metadata().ok().and_then(|m| m.modified().ok()).zip(cutoff).is_some_and(|(m, c)| m < c);
        if old {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

/// 等本機 ComfyUI 單一編碼工作跑完（支援使用者中途按停止）
async fn wait_local_encode(app: &Shared, pid: &str, token: &CancellationToken) -> Result<(), String> {
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(600);
    loop {
        if token.is_cancelled() {
            let _ = app.comfy.post("/interrupt", &json!({})).await;
            return Err("已停止".into());
        }
        if tokio::time::Instant::now() >= deadline {
            let _ = app.comfy.post("/interrupt", &json!({})).await;
            return Err("第 1 段編碼逾時（超過 10 分鐘）".into());
        }
        tokio::time::sleep(std::time::Duration::from_millis(1500)).await;
        let Ok(hist) = app.comfy.get(&format!("/history/{pid}")).await else { continue };
        let Some(entry) = hist.get(pid) else { continue };
        let status = entry["status"]["status_str"].as_str().unwrap_or("");
        if status == "error" {
            let msgs = entry["status"]["messages"].to_string();
            return Err(format!("第 1 段編碼失敗：{msgs}"));
        }
        return Ok(());
    }
}

/// 本機兩段式切開編碼／生片：
/// 1) 只載 32B 文字編碼器編完存進 SaveConditioning（count > 1 共用同一份條件檔）
/// 2) 搬進 models\embeddings 後立刻 POST /free 徹底釋放 15GB 記憶體
/// 3) 送出第 2 段（不載 CLIPLoader）並進繪匣任務與圖庫
async fn run_local_split(app: &Shared, task: &str, p: &Value, count: i64, has_ref_latents: bool, token: &CancellationToken) -> Result<Value, String> {
    app.pe.release_for_generation().await?;
    let _ = app.comfy.post("/free", &json!({"unload_models": true, "free_memory": true})).await;

    let emb_dir = app.paths.comfy_root.join("models").join("embeddings");
    let emb_for_sweep = emb_dir.clone();
    let _ = blocking(move || {
        let _ = std::fs::create_dir_all(&emb_for_sweep);
        sweep_stale_conds(&emb_for_sweep);
    })
    .await;

    let cond_tag = format!("anima_h3_cond_{:012x}", super::api_director::random_seed() as u64 & 0xffff_ffff_ffff);
    let (pp0, input0, tag0) = (one(p, 0), app.paths.input.clone(), cond_tag.clone());
    let first_split = blocking(move || h3::build_split(&pp0, &input0, 0, &tag0, has_ref_latents)).await.map_err(|e| e.0)?;

    emit(app, task, "running", "第 1／2 段：32B 文字編碼中…", json!({}));
    let enc_pid = app.comfy.submit(&Value::Object(first_split.encode_nodes), &json!({})).await.map_err(|e| e.0)?;
    wait_local_encode(app, &enc_pid, token).await?;

    emit(app, task, "running", "暫存條件並釋放 32B 文字編碼器記憶體…", json!({}));
    // 有負面提示詞時是兩份條件檔
    for (output_name, emb_name) in [(first_split.cond_output_name, first_split.cond_emb_name)].into_iter().chain(first_split.negative) {
        let bytes = app.comfy.view(&output_name, "conditioning", "output").await.map_err(|e| format!("讀取第 1 段編碼檔失敗：{}", e.0))?;
        let (dir, emb_path) = (emb_dir.clone(), emb_dir.join(&emb_name));
        let out_tmp = app.paths.output.join("conditioning").join(&output_name);
        blocking(move || -> Result<(), String> {
            std::fs::create_dir_all(&dir).map_err(|e| format!("建立 embeddings 資料夾失敗：{e}"))?;
            std::fs::write(&emb_path, &bytes).map_err(|e| format!("寫入暫存條件檔失敗：{e}"))?;
            let _ = std::fs::remove_file(&out_tmp);
            Ok(())
        })
        .await?;
    }

    // 關鍵：把 15GB Qwen3-VL 徹底清出 RAM＋VRAM 再載入 13GB 影片模型
    let _ = app.comfy.post("/free", &json!({"unload_models": true, "free_memory": true})).await;
    tokio::time::sleep(std::time::Duration::from_millis(1500)).await;
    if token.is_cancelled() {
        return Err("已停止".into());
    }
    let _ = app.comfy.object_info("ConditioningLoader").await;

    emit(app, task, "running", "第 2／2 段：排入本機 ComfyUI 生片…", json!({}));
    let mut jobs: Vec<String> = vec![];
    for i in 0..count {
        let pp = one(p, i);
        let (q, input, tag) = (pp.clone(), app.paths.input.clone(), cond_tag.clone());
        let sp = blocking(move || h3::build_split(&q, &input, i, &tag, has_ref_latents)).await.map_err(|e| e.0)?;
        let mut params = pp.clone();
        params["seed"] = sp.info["seed"].clone();
        params["prompt_resolved"] = sp.info["prompt"].clone();
        params["split_encode"] = json!(true);
        let pid = app.comfy.submit(&Value::Object(sp.sample_nodes), &json!({"anima_params": params})).await.map_err(|e| e.0)?;
        app.db.add_job(&pid, &params, &sp.info).map_err(|e| e.to_string())?;
        app.comfy.sync_job(&pid).await;
        jobs.push(pid);
    }
    *app.last_family.lock().unwrap_or_else(|e| e.into_inner()) = "h3".into();
    Ok(json!({"jobs": jobs}))
}

pub async fn stop(State(app): State<Shared>, Body(b): Body) -> ApiResult {
    let task = tx(&b["task"]);
    match app.h3.take(&task) {
        Some(t) => {
            t.cancel();
            ok(json!({"ok": true}))
        }
        None => Err(bad("這個工作已經結束了")),
    }
}

// ---------------------------------------------------------------- AI 幫我寫
/// 模式 → 官方指南的模式名稱、用哪份系統提示詞
pub fn writer_of(mode: &str) -> (&'static str, &'static str) {
    match mode {
        "t2v" => ("T2VA", "agent_h3_base"),
        "i2v" | "continue" => ("I2VA", "agent_h3_base"),
        "fl2v" => ("FL2VA", "agent_h3_base"),
        "board" => ("Board", "agent_h3_board"),
        _ => ("Ref2VA", "agent_h3_ref"),
    }
}

/// 送給腦袋的那段請求（模式、秒數、素材清單、想法）
pub fn writer_request(mode: &str, secs: f64, media: &[Value], idea: &str, trigger: Option<&str>) -> String {
    let (name, _) = writer_of(mode);
    let mut t = format!("Mode: {name}\nDuration: {:.2} seconds\n", h3::length_of(secs) as f64 / h3::FPS as f64);
    if mode == "continue" {
        t.push_str("This clip continues directly from the end of the previous clip (no cut, no reset). The previous clip's last frames are already pinned at the start of this clip, so there is no <Picture 1>: do not write any <Picture N> tag.\n");
    }
    if !media.is_empty() {
        t.push_str("Media (in order):\n");
        for m in media {
            let label = tx(&m["label"]);
            let role = tx(&m["role"]);
            // 素材板裡不進提示詞編號的（接續、整段改造、骨架控制、釘住的聲音）：沒有標籤
            let label = if label.is_empty() { "(not named in the prompt)".to_string() } else { label };
            t.push_str(&format!("- {label}: {role}\n"));
        }
    }
    if let Some(trig) = trigger {
        t.push_str(&format!("The final prompt must start with the trigger word \"{trig}\".\n"));
    }
    t.push_str(&format!("\nRequest:\n{}", idea.trim()));
    t
}

/// 去掉模型多包的 ``` 圍欄和前後說明
pub fn clean_prompt(s: &str) -> String {
    let t = s.trim();
    let t = t.strip_prefix("```text").or_else(|| t.strip_prefix("```")).unwrap_or(t);
    let t = t.strip_suffix("```").unwrap_or(t);
    t.trim().to_string()
}

/// 素材板的寫手回的 JSON 分鏡：{summary, style, shots:[…], soundscape, music, notes?}；讀不懂回 None（網頁改放純文字）
pub fn board_plan_of(s: &str) -> Option<Value> {
    let t = clean_prompt(s);
    let (a, b) = (t.find('{')?, t.rfind('}')?);
    let v: Value = serde_json::from_str(t.get(a..=b)?).ok()?;
    let shots = v["shots"].as_array()?;
    (!shots.is_empty() && shots.iter().all(|x| x.is_object())).then_some(v)
}

/// {idea, mode, seconds, media: [{label, role, name?}], brain: 9b|35b|cloud, path?, plan?} → {prompt}；素材板（mode board）→ {plan} 或 {prompt}
/// 頁面送來的腦袋：9b／35b／cloud／api（預設連線）／api:<連線 id>；其他當 35b（2026-12-12 起 9B 退場）
pub(super) fn page_brain(b: &Value) -> String {
    match tx(&b["brain"]).as_str() {
        "9b" => "9b".into(),
        "cloud" => "cloud".into(),
        "api" => "api".into(),
        x if x.strip_prefix("api:").is_some_and(|i| !i.is_empty()) => x.into(),
        _ => "35b".into(),
    }
}

/// 「AI 幫我寫」用哪顆腦袋：頁面的 b.brain 再照 API 頁對照表的 feature 那列決定（H3 寫手、拍攝單和其他寫手頁共用）；
/// 雲端的話要開好、而且有裝助手的腦袋。回 (9b|35b|cloud|api, 遠端, 指令預設)
pub(super) fn brain_of(app: &Shared, b: &Value, feature: &str) -> Result<(String, Option<crate::pe::Remote>, Option<crate::brains::Preset>), super::ApiError> {
    use crate::brains::Brain;
    let (sel, preset, _) = app.brains.resolve(feature, &page_brain(b)).map_err(bad)?;
    let brain = match sel {
        Brain::Api { remote, .. } => return Ok(("api".into(), Some(remote), preset)),
        Brain::Cloud => "cloud".to_string(),
        Brain::Local(m) => if m == "35b" { "35b" } else { "9b" }.to_string(),
    };
    let remote = if brain == "cloud" {
        if app.agent.cloud.live_packs().is_some_and(|p| !p.agent) {
            return Err(bad("雲端這台沒裝助手的腦袋：改用本機的 9B／35B，或雲端勾「生圖助手」"));
        }
        Some(app.agent.cloud.endpoints().ok_or_else(|| bad("雲端還沒開好"))?.remote())
    } else {
        None
    };
    Ok((brain, remote, preset))
}

pub async fn write(State(app): State<Shared>, Body(b): Body) -> ApiResult {
    let idea = tx(&b["idea"]);
    if idea.trim().is_empty() {
        return Err(bad("先用中文寫想要的畫面、動作、台詞或聲音"));
    }
    let mode = match tx(&b["mode"]).as_str() {
        "" => "t2v".to_string(),
        m => m.to_string(),
    };
    let secs = b.get("seconds").and_then(Value::as_f64).unwrap_or(5.0);
    let media: Vec<Value> = b["media"].as_array().cloned().unwrap_or_default();
    let trigger = h3::MODE_LORAS.iter().find(|(m, ..)| *m == mode).map(|(_, _, t)| *t);
    let (_, sys_id) = writer_of(&mode);
    let system = app.pe.agent_text(sys_id);
    let mut req = writer_request(&mode, secs, &media, &idea, trigger);
    if mode == "board" {
        // 素材板：哪一條路（參考路六段、關鍵幀路三段）、使用者已經寫的分鏡（擴寫，不要丟）
        let path = match tx(&b["path"]).as_str() {
            "" => "Ref2VA".to_string(),
            x => x.to_string(),
        };
        req = req.replacen("Mode: Board\n", &format!("Mode: Board (prompt path: {path})\n"), 1);
        if b["plan"]["shots"].as_array().is_some_and(|a| !a.is_empty()) {
            req.push_str(&format!("\n\nCurrent plan (keep what the user wrote, fill the gaps, rewrite in English):\n{}", b["plan"]));
        }
    }
    let mut parts = vec![json!({"type": "text", "text": req})];
    // 圖片素材給腦袋看（最多 6 張，長邊 768）
    for m in media.iter().filter(|m| kind_of(&tx(&m["name"])) == Some(Kind::Image)).take(6) {
        let f: PathBuf = app.paths.input.join(super::basename(&tx(&m["name"])));
        let fp = f.clone();
        if let Ok(Ok(part)) = tokio::task::spawn_blocking(move || crate::pe::image_url_jpeg(&fp, 768)).await {
            parts.push(json!({"type": "text", "text": format!("{}:", tx(&m["label"]))}));
            parts.push(part);
        }
    }
    let msgs = json!([{"role": "system", "content": system}, {"role": "user", "content": parts}]);
    let (brain, remote, preset) = brain_of(&app, &b, "h3writer")?;
    let rid = format!("h3w-{:x}", super::api_director::random_seed());
    // 套了指令預設：素材板要 JSON 分鏡，其他只要提示詞本身
    let note = if mode == "board" { crate::brains::FORMAT_JSON } else { crate::brains::FORMAT_TEXT_PROMPT };
    let (content, _) = app.pe.agent_chat(&rid, &msgs, 6144, 0.6, app.brains.budget("h3writer"), &brain, remote.as_ref(), preset.as_ref(), Some(note)).await.map_err(bad)?;
    if mode == "board" {
        if let Some(plan) = board_plan_of(&content) {
            return ok(json!({"plan": plan}));
        }
    }
    let prompt = clean_prompt(&content);
    if prompt.is_empty() {
        return Err(bad("腦袋沒寫出東西：換一顆腦袋或把想法寫具體一點再試"));
    }
    ok(json!({"prompt": prompt}))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 2026-10-30 使用者轉來的回報：影片模型沒裝也照送 ComfyUI，失敗後叫人去刷新 LoRA。送出前就講清楚缺哪個檔
    #[test]
    fn image_weights_never_count_as_video(){
        let names=vec!["h3/minimax_h3_image_pruned_w4a8.safetensors".to_string(),"MiniMax-H3-Image.gguf".into(),"H3/qwen.safetensors".into()];
        assert!(keep_h3(names,&[]).is_empty());
        assert!(h3ish("models/10Eros_Max_h3_TURBO-hybrid_beta5_w4a8_14gb_optimized.safetensors"));
    }
    #[test]
    fn real_upscaler_only(){
        assert!(!has_h3_upscaler(&[json!("none"),json!("steppe_wan_2_1_200M_1step.safetensors")],h3::UPSCALER));
        assert!(has_h3_upscaler(&[json!(format!("h3/{}",h3::UPSCALER))],h3::UPSCALER));
    }
    #[test]
    fn missing_files_listed() {
        let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        let want = |model: &str| Needs::of(&json!({}), model).unwrap();
        let only_unet = LocalFiles { unets: s(&[h3::MODEL_W4A8]), clips: vec![], vaes: vec![] };
        assert_eq!(local_missing(&only_unet, &want(h3::MODEL_W4A8)), vec![h3::TE, h3::VAE, h3::AVAE]);
        let all = LocalFiles { unets: s(&[h3::MODEL_W4A8]), clips: s(&[h3::TE]), vaes: s(&[h3::VAE, h3::AVAE]) };
        assert!(local_missing(&all, &want(h3::MODEL_W4A8)).is_empty());
        let nested=LocalFiles{unets:all.unets.clone(),clips:vec!["H3/qwen3vl_32b_minimax_h3_int8_convrot.safetensors".into()],vaes:all.vaes.iter().map(|f|format!("H3/{f}")).collect()};
        assert!(local_missing(&nested,&want(h3::MODEL_W4A8)).is_empty());
        assert_eq!(local_missing(&all, &want("my-own-h3.safetensors")), vec!["my-own-h3.safetensors"]);
        // 自己選的編碼器、VAE 也照清單核對
        let own = Needs::of(&json!({"te": "t.gguf", "vae": "v.safetensors", "audio_vae": "a.safetensors"}), h3::MODEL_W4A8).unwrap();
        assert_eq!(local_missing(&all, &own), vec!["t.gguf", "v.safetensors", "a.safetensors"]);
        assert!(Needs::of(&json!({"vae": "../v"}), "m").is_err());
    }

    /// 雲端送 H3 之前：沒開好、沒裝 H3 包都要擋（導演台跟 /api/h3/generate 同一句）
    #[test]
    fn cloud_ready_checks_packs() {
        use super::super::api_cloud::Packs;
        assert!(cloud_ready(None).unwrap_err().contains("雲端還沒開好"));
        assert!(cloud_ready(Some(Packs { agent: true, h3: false, h3x: false })).unwrap_err().contains("沒裝 H3 影片包"));
        assert!(cloud_ready(Some(Packs { agent: false, h3: true, h3x: false })).is_ok());
    }

    /// 生成頁「動起來」的首幀是一般 input 圖名：複製成 h3_ 開頭的素材名，雲端上傳、名稱檢查才認得
    #[test]
    fn gen_first_frame_becomes_h3_media() {
        let dir = std::env::temp_dir().join(format!("anima_h3_adopt_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("aw_123.png"), b"png").unwrap();
        let mut p = json!({"first": "aw_123.png"}).as_object().unwrap().clone();
        adopt_first(&dir, &mut p).unwrap();
        let n = p["first"].as_str().unwrap().to_string();
        assert!(media_name_ok(&n), "{n}");
        assert_eq!(std::fs::read(dir.join(&n)).unwrap(), b"png");
        // 已經是素材名：不動
        adopt_first(&dir, &mut p).unwrap();
        assert_eq!(p["first"], json!(n));
        let mut gone = json!({"first": "aw_missing.png"}).as_object().unwrap().clone();
        assert!(adopt_first(&dir, &mut gone).is_err());
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// 「動起來」選雲端：送生成頁的參數（gen），在這裡換成 H3 的；H3 影片台照舊送 params
    #[test]
    fn gen_body_converts() {
        let h = params_of(&json!({"gen": {"prompt": "x", "init_image": "a.png", "video_res": "480p"}}), &[]).unwrap();
        assert_eq!((h["h3_mode"].as_str(), h["quality"].as_str()), (Some("i2v"), Some("fast")));
        let raw = json!({"params": {"h3_mode": "t2v", "prompt": "y"}});
        assert_eq!(Value::Object(params_of(&raw, &[]).unwrap()), raw["params"]);
        assert!(params_of(&json!({}), &[]).is_err());
        assert!(params_of(&json!({"gen": {"prompt": ""}}), &[]).is_err());
    }

    #[test]
    fn gen_params_become_h3() {
        let p = |v: Value| v.as_object().unwrap().clone();
        let models = vec!["10Eros_Max_h3_TURBO-hybrid_beta5_int8.safetensors".to_string(), "10Eros-Max-Turbo-Beta5-Q3_K_M.gguf".to_string()];
        let h = from_gen(&p(json!({"prompt": "she waves", "init_image": "a.png", "video_seconds": 3, "video_res": "480p", "seed": 7})), &models).unwrap();
        assert_eq!((h["h3_mode"].as_str(), h["first"].as_str(), h["quality"].as_str(), h["seconds"].as_f64()), (Some("i2v"), Some("a.png"), Some("fast"), Some(3.0)));
        assert_eq!(h["model"], "10Eros-Max-Turbo-Beta5-Q3_K_M.gguf", "沒有 w4a8 時用 GGUF");
        let with_w4 = [models.clone(), vec!["minimax_h3_fl2va_pruned_w4a8_mixed.safetensors".into(), h3::MODEL_W4A8.into()]].concat();
        assert_eq!(from_gen(&p(json!({"prompt": "x"})), &with_w4).unwrap()["model"], h3::MODEL_W4A8, "10Eros w4a8 最優先、不挑官方 fl2va");
        assert_eq!(h["seed"], 7);
        assert!(h["prompt"].as_str().unwrap().starts_with("integrated_multimodal_description: [Shot 1] she waves"));
        // 沒圖＝文生影片、照寬高挑比例、720p＝高畫質、已經是 H3 格式就不包
        let h = from_gen(&p(json!({"prompt": "integrated_multimodal_description: x", "width": 832, "height": 1216, "video_res": "720p"})), &[]).unwrap();
        assert_eq!((h["h3_mode"].as_str(), h["aspect"].as_str(), h["quality"].as_str()), (Some("t2v"), Some("3:4"), Some("high")));
        assert_eq!(h["prompt"], "integrated_multimodal_description: x");
        assert_eq!(h["model"], h3::MODEL);
        assert!(h["seed"].as_i64().unwrap() >= 0);
        // 指定模型、擋路徑、沒提示詞
        assert_eq!(from_gen(&p(json!({"prompt": "x", "h3_model": "m.safetensors"})), &models).unwrap()["model"], "m.safetensors");
        assert!(from_gen(&p(json!({"prompt": "x", "init_image": "..\\a.png"})), &models).is_err());
        assert!(from_gen(&p(json!({"prompt": " "})), &models).is_err());
    }

    #[test]
    fn chunks_fit_installed_nodes() {
        let p = |v: Value| v.as_object().unwrap().clone();
        // 節點在：什麼都不動
        let mut a = p(json!({"ff_chunks": 8}));
        fit_chunks(&mut a, true).unwrap();
        assert_eq!(a["ff_chunks"], 8);
        // 沒裝、自動：改成不切
        let mut b = p(json!({}));
        fit_chunks(&mut b, false).unwrap();
        assert_eq!(b["ff_chunks"], 1);
        // 沒裝、使用者自己開：講清楚要裝 KJNodes
        assert!(fit_chunks(&mut p(json!({"ff_chunks": 8})), false).unwrap_err().contains("KJNodes"));
        let mut c = p(json!({"ff_chunks": 1}));
        fit_chunks(&mut c, false).unwrap();
        assert_eq!(c["ff_chunks"], 1);
    }

    #[test]
    fn templates_parse() {
        // 玩法牆的範本：讀得進來、id 不重複、模式都認得、提示詞裡的 {欄位} 都有填空（{secs} 程式自己填）、素材說明括號成對（沒被切掉一半）
        let t: Vec<Value> = serde_json::from_str(TEMPLATES).unwrap();
        let mut ids = std::collections::HashSet::new();
        for x in &t {
            let id = tx(&x["id"]);
            assert!(ids.insert(id.clone()), "重複的 id：{id}");
            assert!(h3::MODES.contains(&tx(&x["mode"]).as_str()), "{id}");
            let keys: Vec<String> = x["inputs"].as_array().into_iter().flatten().map(|i| tx(&i["key"])).collect();
            let tpl = tx(&x["template_en"]);
            let mut rest = tpl.as_str();
            while let Some(i) = rest.find('{') {
                rest = &rest[i + 1..];
                let k: String = rest.chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '_').collect();
                if !k.is_empty() && rest[k.len()..].starts_with('}') {
                    assert!(k == "secs" || keys.contains(&k), "{id} 的 {{{k}}} 沒有填空");
                }
            }
            for s in x["slots"].as_array().into_iter().flatten() {
                let role = tx(&s["role"]);
                assert!(!role.is_empty() && role.matches('（').count() == role.matches('）').count(), "{id} 的素材說明：{role}");
            }
        }
    }

    #[test]
    fn busy_while_task_runs() {
        // 雲端閒置自動關機要把 H3 的工作也算進「在忙」（審查第 3 點：傳大影片時被刪機）
        let h = H3::default();
        assert!(!h.any_running());
        h.put("t", CancellationToken::new());
        assert!(h.any_running());
        h.take("t");
        assert!(!h.any_running());
    }

    #[test]
    fn media_name_must_be_ours() {
        // 送出的素材只能是 /api/h3/media 放進 input 的檔（審查第 11 點：別的路徑會被傳上雲端）
        assert!(media_name_ok("h3_0a1b2c.png") && media_name_ok("h3_0a1b2c.mp4") && media_name_ok("h3_0a1b2c.wav"));
        assert!(!media_name_ok("../../.ssh/h3_x.png"));
        assert!(!media_name_ok("sub\\h3_x.png"));
        assert!(!media_name_ok("id_ed25519"));
        assert!(!media_name_ok("h3_x.exe"));
        assert!(!media_name_ok("x.png"));
    }

    #[test]
    fn convert_writes_part_first() {
        // 轉檔先寫到各自的暫存檔、成功才改名（審查第 12 點：半截檔被當快取、兩格同檔互蓋）
        let a = part_path(Path::new("in/h3_ab.mp4"));
        let b = part_path(Path::new("in/h3_ab.mp4"));
        assert_ne!(a, b);
        let n = a.file_name().unwrap().to_str().unwrap();
        assert!(n.starts_with("h3_ab.") && n.ends_with(".part.mp4"), "{n}");
        assert_eq!(a.parent(), Some(Path::new("in")));
    }

    #[test]
    fn friendly_error_maps() {
        assert!(friendly_error("torch.OutOfMemoryError: CUDA out of memory. Tried to allocate").starts_with("顯存不夠"));
        assert!(friendly_error("Value not in list: unet_name: '10Eros_Max_h3.safetensors' not in []").contains("H3 影片包"));
        assert_eq!(friendly_error("別的錯"), "別的錯");
    }

    #[test]
    fn safe_video_color_mask() {
        let key=json!({"mask_color":{"rgb":0xc60707,"range":16}});
        let op=Guide::parse(&key,Kind::Video).unwrap().unwrap();
        assert!(op.filter().contains("chromakey=0xc60707:0.16:0.016,alphaextract,negate"));
        assert!(Guide::parse(&key,Kind::Image).is_err());
        for bad in [json!({"rgb":"red:0.2","range":12}),json!({"rgb":0,"range":90}),json!({"rgb":16777216,"range":4})]{
            assert!(Guide::parse(&json!({"mask_color":bad}),Kind::Video).is_err());
        }
        assert!(Guide::parse(&json!({"control_edges":true,"mask_color":{"rgb":20,"range":12}}),Kind::Video).is_err());
    }

    #[test]
    fn control_edges_drop_sound_and_keep_timing() {
        let make = |edges| media_args(Path::new("in.mp4"), Path::new("edges.mp4"), Kind::Video, 0.0, if edges {Some(&Guide::Edges)} else {None}).join(" ");
        let args = make(true);
        assert!(args.contains("-protocol_whitelist file -i in.mp4"));
        assert!(args.contains("-an -r 24") && !args.contains("0:a") && args.contains("edgedetect="));
        // Boost the grayscale lines BEFORE conversion to video range. lutyuv would
        // also multiply the Y=16 pedestal, turning a black control map gray.
        assert!(args.contains("mode=wires,lut=y=val*6,format=yuv420p"));
        assert!(!make(false).contains("edgedetect"));
    }

    #[test]
    fn ffmpeg_args_for_media() {
        let v = ffmpeg_args(Path::new("a.mov"), Path::new("b.mp4"), Kind::Video, MAX_SECS).join(" ");
        assert!(v.contains("-r 24") && v.contains("-t 15") && v.ends_with("b.mp4") && v.contains("0:a:0?"), "{v}");
        assert!(v.contains("-protocol_whitelist file -i a.mov"), "{v}");
        let a = ffmpeg_args(Path::new("a.mp3"), Path::new("b.wav"), Kind::Audio, MAX_SECS).join(" ");
        assert!(a.contains("-t 15") && a.contains("-vn") && !a.contains("-r 24"), "{a}");
        // 拍長片用的原片：自己決定截到幾秒，0＝整支；不同長度各存各的檔
        let v = ffmpeg_args(Path::new("a.mov"), Path::new("b.mp4"), Kind::Video, 0.0).join(" ");
        assert!(!v.contains("-t ") && v.contains("-r 24"), "{v}");
        assert_eq!(media_cut(&Value::Null).unwrap(), (15.0, String::new()));
        assert_eq!(media_cut(&json!(0)).unwrap().1, "_full");
        assert_eq!(media_cut(&json!(42.5)).unwrap(), (42.5, "_t42500".into()));
        assert!(media_cut(&json!(-1)).is_err() && media_cut(&json!("x")).is_err());
        assert_eq!(kind_of("x.MP4"), Some(Kind::Video));
        assert_eq!(kind_of("x.webp"), Some(Kind::Image));
        assert_eq!(kind_of("x.flac"), Some(Kind::Audio));
        assert_eq!(kind_of("x.exe"), None);
    }

    #[test]
    fn board_helpers() {
        let p = json!({"h3_mode": "board", "items": [{"kind": "image", "name": "a.png", "use": "ref"}, {"kind": "video", "name": "v.mp4", "use": "guide", "lora": "vfx"}]});
        assert_eq!(media_names(&p), vec!["a.png", "v.mp4"]);
        assert!(needs_advanced(&p));
        assert!(!needs_advanced(&json!({"h3_mode": "board", "items": [{"kind": "video", "name": "v.mp4", "use": "guide", "lora": ""}]})));
        assert!(needs_advanced(&json!({"h3_mode": "board", "lora_mode": "live", "items": []})));
        assert!(needs_advanced(&json!({"h3_mode": "swap"})) && !needs_advanced(&json!({"h3_mode": "i2v"})));
        let plan = board_plan_of("好的：\n```json\n{\"summary\": \"s\", \"shots\": [{\"start\": 0, \"picture\": \"p\"}]}\n```").unwrap();
        assert_eq!(plan["shots"][0]["picture"], "p");
        assert!(board_plan_of("{\"shots\": []}").is_none() && board_plan_of("no json").is_none());
        let m = vec![json!({"label": "", "role": "continues from the previous clip"})];
        let t = writer_request("board", 5.0, &m, "點子", None);
        assert!(t.starts_with("Mode: Board\n") && t.contains("- (not named in the prompt): continues"), "{t}");
        assert_eq!(writer_of("board"), ("Board", "agent_h3_board"));
    }

    #[test]
    fn media_names_collects_all() {
        let p = json!({"first": "a.png", "last": "b.png", "refs": {"images": ["a.png", "c.png"], "videos": ["v.mp4"], "audios": ["s.wav"]},
                       "keys": [{"image": "k.png", "secs": 1}], "source": "src.mp4", "prev": ""});
        assert_eq!(media_names(&p), vec!["a.png", "b.png", "src.mp4", "c.png", "v.mp4", "s.wav", "k.png"]);
        // 覆寫換上的素材也要檢查、上傳
        let p = json!({"overrides": [{"class": "LoadImage", "title": "h3_a.png", "inputs": {"image": "h3_b.png"}}, {"class": "KSamplerSelect", "inputs": {"sampler_name": "euler"}}]});
        assert_eq!(media_names(&p), vec!["h3_b.png"]);
    }

    #[test]
    fn writer_request_text() {
        let m = vec![json!({"label": "<Picture 1>", "role": "the character", "name": "a.png"})];
        let t = writer_request("swap", 10.0, &m, "換成我的角色", Some("body_swap:"));
        assert!(t.starts_with("Mode: Ref2VA\nDuration: 10.12 seconds"), "{t}");
        assert!(t.contains("- <Picture 1>: the character") && t.contains("body_swap:") && t.ends_with("換成我的角色"));
        assert_eq!(writer_of("fl2v"), ("FL2VA", "agent_h3_base"));
        assert_eq!(clean_prompt("```text\nhello\n```"), "hello");
    }

    #[test]
    fn resolve_local_split_rules() {
        let i2v = json!({"h3_mode": "i2v", "prompt": "x", "first": "h3_a.png"});
        let ref_vid = json!({"h3_mode": "ref2v", "prompt": "<Video 1>", "refs": {"videos": ["h3_v.mp4"]}});
        // Auto：w4a8／GGUF 且有節點時自動開；int8 不自動切
        assert!(resolve_local_split(&i2v, h3::MODEL_W4A8, true, true).unwrap());
        assert!(resolve_local_split(&i2v, "10Eros-Q4.gguf", true, true).unwrap());
        assert!(!resolve_local_split(&i2v, h3::MODEL, true, true).unwrap());
        assert!(!resolve_local_split(&i2v, h3::MODEL_W4A8, false, true).unwrap());
        // Auto 遇到不支援兩段式的參考影片 → 靜默回退單圖（false）
        assert!(!resolve_local_split(&ref_vid, h3::MODEL_W4A8, true, true).unwrap());
        // Off：一律關
        let mut off = i2v.clone();
        off["split_encode"] = json!("off");
        assert!(!resolve_local_split(&off, h3::MODEL_W4A8, true, true).unwrap());
        // On：強制開（缺節點或不支援玩法時回錯）
        let mut on = i2v.clone();
        on["split_encode"] = json!("on");
        assert!(resolve_local_split(&on, h3::MODEL, true, true).unwrap());
        assert!(resolve_local_split(&on, h3::MODEL, false, true).is_err());
        let mut on_vid = ref_vid.clone();
        on_vid["split_encode"] = json!("on");
        assert!(resolve_local_split(&on_vid, h3::MODEL_W4A8, true, true).is_err());
    }
}
