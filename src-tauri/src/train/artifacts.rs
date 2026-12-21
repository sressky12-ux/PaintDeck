//! 自動打標、訓練產物整理、C 站請求與驗收樣本。

use super::*;
use super::dataset::{QUALITY, norm};
use super::configs::{pnum, save_interval};

// ================================================================ 打標

pub(super) fn quality_noise(tag: &str) -> bool {
    let t = norm(tag);
    QUALITY.contains(&t.as_str()) || t.starts_with("score ") || t.starts_with("year ")
}

/// 訓練開跑前的「實際生效摘要」（C1-9）：把引擎真正會用的重點設定白話列出來
pub fn execution_summary(p: &Value, fam: &Fam, vram_gb: f64, engine: &str) -> Vec<String> {
    let mut out = Vec::new();
    if engine == "kohakumoss" {
        let kp = &p["kohaku_params"];
        let steps = kp["steps"].as_u64().unwrap_or(1000);
        let saves = kohaku_saves(kp);
        let grad_acc = kohaku_grad_acc(kp);
        let dim = kp["dim"].as_u64().unwrap_or(16);
        let alpha = kp["alpha"].as_f64().unwrap_or(dim as f64);
        let lr = kp["lr"].as_f64().unwrap_or(1e-4);
        let sched = kp["schedule"].as_str().unwrap_or("cosine");
        let warmup = kp["warmup"].as_u64().unwrap_or(50);
        out.push("引擎：KohakuMoss（只煉主模型，文字編碼器不參與）".into());
        out.push(format!("步數：{steps} 步 × 累積 {grad_acc}、存 {saves} 版；Rank {dim} / Alpha {alpha}、學習率 {lr}（{sched}，預熱 {warmup} 步）"));
        if kp["loss_mask"] == true {
            out.push("遮罩訓練：開啟（masked_mse，會讀取同名 .mask.png）".into());
        }
        if kp["caption_mix"] == true {
            out.push("多格式描述：開啟（讀取同名 .json，TEXT_DROP = 0）".into());
        }
    } else {
        let steps = (pnum(p, "steps", 1000.0) as u64).max(1);
        let every = save_interval(steps, (pnum(p, "epochs", 5.0) as u64).max(1));
        let epochs = steps.div_ceil(every);
        let rank = pnum(p, "rank", f64::from(fam.rank)) as u64;
        let alpha = pnum(p, "alpha", rank as f64) as u64;
        let lr = pnum(p, "lr", fam.lr);
        let optimizer = p.get("params").and_then(|x| x.get("optimizer")).and_then(Value::as_str).unwrap_or("adamw8bit");
        let low_vram = vram_gb < fam.min_vram_gb * 1.5;
        let samples = p.get("samples").and_then(Value::as_array).map(|a| a.iter().filter(|s| !s.as_str().unwrap_or("").trim().is_empty()).count()).unwrap_or(0);
        out.push("引擎：ai-toolkit（只煉主模型，文字編碼器凍結；排程沿用引擎預設 constant）".into());
        out.push(format!("步數：{steps} 步、每 {every} 步存一版（共 {epochs} 版）；Rank {rank} / Alpha {alpha}、{optimizer}、學習率 {lr}"));
        if low_vram || fam.quant.is_some() {
            out.push(format!("省顯存：low_vram={}、量化={}", if low_vram { "開" } else { "關" }, if fam.quant.is_some() { "開（快取文字編碼）" } else { "關" }));
        }
        if let Some(prev) = p.get("params").and_then(|x| x.get("pretrained_lora_path")).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) {
            out.push(format!("追加訓練起點：{prev}（會以新一輪存檔，不覆蓋原 LoRA）"));
        }
        if samples > 0 {
            out.push(format!("樣張：每 {every} 步畫 {samples} 張（固定種子 42，略過第 0 步）"));
        } else {
            out.push("樣張：未填寫預覽提示詞，訓練中不會產出樣張".into());
        }
    }
    out
}

/// 偵測圖片反推結果中的浮水印／簽名／文字類標籤（B-8），讓前端提醒使用者裁切或留意
pub fn watermark_tags(general: &[(String, f64)]) -> Vec<String> {
    const TEXT_TAGS: &[&str] = &["english text", "chinese text", "japanese text", "text", "speech bubble"];
    let mut found = Vec::new();
    for (tag, _) in general {
        let n = norm(tag);
        if crate::tagclean::NOISE.contains(&n.as_str()) || TEXT_TAGS.contains(&n.as_str()) {
            let clean = tag.replace('\\', "");
            if !found.contains(&clean) {
                found.push(clean);
            }
        }
    }
    found
}

/// 反推結果 → 訓練用的 tag 描述（不含觸發詞）。general／character＝[(tag, 分數)]，分數高到低。
/// 畫風：內容照實寫、畫風／畫師／品質類拿掉；角色：角色名不寫（交給觸發詞）。括號還原成沒有反斜線的。
pub fn tags_caption(general: &[(String, f64)], character: &[(String, f64)], kind: &str) -> String {
    let style = kind == "style";
    let (order, notes) = crate::tagclean::clean(general, style);
    let dropped: Vec<&str> = notes.iter().map(|(t, _)| t.as_str()).collect();
    let mut out: Vec<String> = order
        .iter()
        .filter(|t| !dropped.contains(&t.as_str()))
        .filter(|t| if style { !style_noise(t) } else { !quality_noise(t) })
        .map(|t| t.replace('\\', ""))
        .collect();
    if kind != "character" {
        out.extend(character.iter().map(|(t, _)| t.replace('\\', "")));
    }
    out.join(", ")
}

/// 句子家族看圖寫描述時給語言模型的指示
pub fn caption_system(kind: &str, video: bool) -> String {
    let mut s = String::from(
        "You write training captions for fine-tuning an image model. Look at the image and describe it in one plain English paragraph of one to three sentences: \
         who or what is in it, clothing, pose and action, expression, setting, lighting and framing. Be literal and specific. \
         Output only the caption, with no preamble, no quotes and no line breaks.",
    );
    match kind {
        "character" => s.push_str(
            " The main character will be named by a trigger word, so refer to them only as \"the character\" and do NOT describe their permanent features \
             (hair colour or hairstyle, eye colour, face, skin, body type). Do describe what changes between images: clothing, pose, expression, background.",
        ),
        "style" => s.push_str(" Do NOT mention the art style, medium, rendering technique, artist or image quality; describe only the content."),
        _ => s.push_str(" Describe everything normally, including the featured object, outfit or concept."),
    }
    if video {
        s.push_str(" This frame comes from a short video clip: also describe the motion and camera movement that the clip most plausibly shows.");
    }
    s
}

// ================================================================ 訓練產物

/// ai-toolkit 釘住的版本（2026-11-09）
pub const TOOLKIT_COMMIT: &str = "9ab33b1104d71bc4c6753761e40466daaadc4a78";

pub const TOOLKIT_VERSION: &str = "0.13.41";
/// 版本須對應 TOOLKIT_COMMIT，需要支援 CUDA 13 的驅動。
pub const TOOLKIT_IMAGE: &str = "ostris/aitoolkit:0.13.41";

/// ai-toolkit 安裝管理器（manager/spec.py）的驅動門檻：驅動只到 CUDA 12.5 以下（550 驅動，租來的 A6000、5880 Ada 常見）就直接擋下，
/// 叫人更新驅動。玩家回報這道檢查多餘：PyTorch 的 cu126 靠 CUDA 小版本相容，舊一點的驅動多半也跑得動。
/// 安裝前把門檻拿掉，一律照 cu126 裝；跑不跑得動交給裝完後的 torch.cuda 檢查判斷（不行會講清楚）。Blackwell 那條另外的檢查不動。
/// 只換這一行；換了 ai-toolkit 版本、這行不在了就什麼都不做。
pub const CUDA_GATE: (&str, &str) = ("if cuda >= (12, 6):", "if True:");

/// 小幫手回報的檔案清單 → 這顆 LoRA 的各版，照步數排：[(第幾版, 檔案相對路徑)]。
/// ai-toolkit 中途存 `<名字>_000000250.safetensors`，最後一版是 `<名字>.safetensors`。
pub fn epoch_names(files: &[String], name: &str) -> Vec<(u32, String)> {
    let mut found: Vec<(u64, &String)> = files
        .iter()
        .filter_map(|f| {
            let base = f.rsplit('/').next()?.strip_suffix(".safetensors")?;
            if base == name {
                return Some((u64::MAX, f));
            }
            let step = base.strip_prefix(name)?.strip_prefix('_')?;
            (step.len() == 9 && step.bytes().all(|b| b.is_ascii_digit())).then(|| step.parse().ok()).flatten().map(|n| (n, f))
        })
        .collect();
    found.sort();
    found.into_iter().enumerate().map(|(i, (_, f))| (i as u32 + 1, f.clone())).collect()
}

/// 樣張檔名 `<時間>__<9 位步數>_<第幾句>.jpg` → (步數, 第幾句)
pub fn sample_step(file: &str) -> Option<(u64, u32)> {
    let base = file.rsplit('/').next()?;
    let (stem, _ext) = base.rsplit_once('.')?;
    let (_, rest) = stem.split_once("__")?;
    let (step, idx) = rest.split_once('_')?;
    Some((step.parse().ok()?, idx.parse().ok()?))
}

/// 雲端訓練粗估：(小時, 美金)。步數 × 這個家族每步大概幾秒，加開機裝環境約 15 分鐘
pub fn estimate(fam: &Fam, steps: u64, usd_per_hour: f64) -> (f64, f64) {
    let hours = (steps as f64 * fam.sec_per_step + 900.0) / 3600.0;
    (hours, hours * usd_per_hour)
}

pub fn image_boot_script(port: u16) -> String {
    format!(r#"set -e
mkdir -p /workspace
echo "$TRAIN_AGENT_B64" | base64 -d > /workspace/agent.py
exec /usr/bin/python3 /workspace/agent.py --host 0.0.0.0 --port {port} --token "$TRAIN_TOKEN" --work /workspace/train_work --toolkit /app/ai-toolkit --python /usr/bin/python3"#)
}

pub fn boot_script(port: u16, root: &str, run: &str, mirror: &str, existing: Option<(&str, &str)>) -> String {
    let setup = match existing {
        Some((dir, py)) => format!("KIT='{dir}'\nPY='{py}'"),
        None => format!("ROOT='{root}'\nVERSION={TOOLKIT_VERSION}\nCOMMIT={TOOLKIT_COMMIT}\nCUDA_PATCH='s/{}/{}/'\n{}",
            CUDA_GATE.0, CUDA_GATE.1, include_str!("../../../resources/train/ssh_install.sh").replace("\r\n", "\n")),
    };
    format!(r#"set -e
if [ -f /etc/network_turbo ]; then source /etc/network_turbo; fi
mode='{mirror}'
if [ "$mode" = auto ]; then
    if curl -s -m 5 -o /dev/null https://www.google.com; then mode=off; else mode=cn; fi
fi
if [ "$mode" = cn ]; then
    export HF_ENDPOINT=https://hf-mirror.com PIP_INDEX_URL=https://pypi.tuna.tsinghua.edu.cn/simple UV_INDEX_URL=https://pypi.tuna.tsinghua.edu.cn/simple UV_PYTHON_INSTALL_MIRROR=https://registry.npmmirror.com/-/binary/python-build-standalone/
    echo '已開啟中國大陸下載加速'
else
    echo '使用主機原本的網路設定'
fi
{setup}
echo '啟動訓練小幫手…'
export TRAIN_TOKEN="$(cat {root}/token)"
exec "$PY" {root}/agent.py --host 127.0.0.1 --port {port} --work {root}/work/{run} --toolkit "$KIT" --python "$PY""#)
}

// ================================================================ C 站

/// C 站 orchestration API 的訓練請求。items＝[(blob 的 AIR, 描述)]。
/// 欄位照舊站 tools\civitai_train.py 的 body()（實際送成功過的那一份），沒驗證過的欄位不亂加。
pub fn civitai_body(p: &Value, fam: &Fam, items: &[(String, String)]) -> Value {
    json!({
        "tags": ["paintdeck", lora_name(p)],
        "steps": [{"$type": "training", "input": {
            "engine": "ai-toolkit",
            "ecosystem": fam.civitai.unwrap_or(fam.id),
            "steps": pnum(p, "steps", 1000.0) as u64,
            "epochs": pnum(p, "epochs", 5.0) as u64,
            "trainingData": {"type": "blobs", "items": items.iter().map(|(air, caption)| json!({"air": air, "caption": caption})).collect::<Vec<_>>()},
        }}],
    })
}

/// 專案檔寫著「還在跑」，但繪匣這邊已經沒有在追（繪匣重開過）：
/// 本機的訓練跟著小幫手一起沒了＝interrupted；雲端訓練機、C 站任務還在外面跑＝detached（按開始可以接回去）。
/// 只改給網頁看的那一份，不存檔。
pub fn fix_stale(p: &mut Value, tracking: bool) {
    if tracking || !matches!(p["run"]["state"].as_str(), Some("starting" | "running")) {
        return;
    }
    let remote = &p["run"]["remote"];
    let alive = match p["run"]["target"].as_str() {
        Some("runpod") => remote["pod"].as_str().is_some_and(|x| !x.is_empty()),
        Some("civitai") => remote["workflow"].as_str().is_some_and(|x| !x.is_empty()),
        // SSH 的小幫手是 setsid nohup 起的，繪匣關掉後還在主機上跑（占顯卡、照樣計費）：
        // 標成「還在外面跑」，按開始會接回同一個、按停止會連過去把它停掉
        Some("ssh") => true,
        _ => false,
    };
    p["run"]["state"] = json!(if alive { "detached" } else { "interrupted" });
}

// ================================================================ 驗收

/// 對照表要畫的格子：每一版 × 每個強度，全部同一個種子。[(第幾版, 強度, 種子)]
pub fn compare_jobs(epochs: &[u32], strengths: &[f64], seed: i64, baseline: bool) -> Vec<(u32, f64, i64)> {
    baseline.then_some((0, 0.0, seed)).into_iter().chain(epochs.iter().flat_map(|&e| strengths.iter().map(move |&s| (e, s, seed)))).collect()
}

/// 對照表送出前擋一下：生圖流程會把「家族跟模型不一樣」的 LoRA 默默略過，那樣整張表每格都一樣、看不出差別。
/// model_fam＝生成頁選的模型看檔頭的家族、lora_fam＝這顆 LoRA 被認成的家族（families 的代號）、
/// workflow_set＝生成頁選的是匯入的工作流組（那條路不照家族篩）。回傳要給使用者看的原因；None＝可以送
pub fn compare_block(fam: &Fam, model_fam: &str, lora_fam: &str, workflow_set: bool) -> Option<String> {
    if fam.video {
        return Some(format!("{} 是影片 LoRA，沒有生圖對照表：到「H3 影片」掛上去試", fam.label));
    }
    if workflow_set {
        return None;
    }
    if model_fam != fam.id {
        return Some(format!("生成頁現在選的模型不是 {} 家族，LoRA 掛不上去（每格會長得一樣）：先到生成頁換成 {} 的模型再出對照表", fam.label, fam.label));
    }
    if lora_fam != fam.id {
        return Some(format!("這顆 LoRA 檔沒被認成 {} 家族，生圖時會被略過：到 LoRA 卡匣把它的底模改成 {} 再試", fam.label, fam.label));
    }
    None
}
