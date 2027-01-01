//! Inventory shared by the model library, shot picker, installer and render guard.
//! The directory is not proof of compatibility: RelayVSR and control weights live beside DiTs.
use super::{model_name, read_state, CHECKPOINT};
use serde::Serialize;
use serde_json::Value;
use std::{
    collections::{BTreeMap, HashMap},
    fs::{self, File},
    io::Read,
    path::{Path, PathBuf},
    sync::{LazyLock, Mutex},
    time::SystemTime,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum State {
    Ready,
    Download,
    Review,
    Incompatible,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Precision {
    Int4,
    Int8,
    Nvfp4,
    Bf16,
    Fp16,
    Fp32,
    Auto,
}
impl Precision {
    pub fn control(self) -> bool {
        matches!(self, Self::Int8 | Self::Bf16 | Self::Fp16 | Self::Fp32)
    }
    pub fn argument(self) -> Option<&'static str> {
        match self {
            Self::Int4 => Some("dit=w4a8"),
            Self::Int8 => Some("dit=int8"),
            _ => None,
        }
    }
}
#[derive(Clone, Debug, Serialize)]
pub struct Entry {
    pub name: String,
    pub source: &'static str,
    pub bytes: u64,
    pub state: State,
    pub precision: Precision,
    pub control: bool,
    pub reason: &'static str,
    pub duplicates: usize,
}
#[derive(Clone, Debug, Serialize)]
pub struct Catalog {
    pub entries: Vec<Entry>,
    pub default: String,
    pub preference: Option<String>,
}
impl Catalog {
    pub fn installed(&self) -> Vec<String> {
        self.entries
            .iter()
            .filter(|e| e.state == State::Ready)
            .map(|e| e.name.clone())
            .collect()
    }
    pub fn choices(&self) -> Vec<String> {
        self.entries
            .iter()
            .filter(|e| matches!(e.state, State::Ready | State::Download))
            .map(|e| e.name.clone())
            .collect()
    }
}
/// Only root-relative forward-slash identifiers. Never accept arbitrary filesystem paths.
pub fn valid(name: &str) -> bool {
    if name.len() > 512 || name.contains(['\\', ':', '*', '?', '"', '<', '>', '|']) {
        return false;
    }
    let mut parts = name.split('/');
    let file = parts.next_back().unwrap_or("");
    model_name(file)
        && parts.clone().count() <= 8
        && parts.all(|d| {
            !d.is_empty()
                && d == d.trim()
                && !d.starts_with(['.', '-'])
                && !d.ends_with('.')
                && !d.chars().any(char::is_control)
        })
}
fn roots(root: &Path, models: &Path) -> [(PathBuf, &'static str); 3] {
    [
        (models.join("tela/diffusion_models"), "tela"),
        (root.join("models/diffusion_models"), "legacy"),
        (models.join("diffusion_models"), "comfy"),
    ]
}
pub fn path(root: &Path, models: &Path, name: &str) -> Option<PathBuf> {
    if !valid(name) {
        return None;
    }
    for (dir, _) in roots(root, models) {
        let file = dir.join(name);
        if !file.is_file() {
            continue;
        }
        if file
            .canonicalize()
            .ok()?
            .starts_with(dir.canonicalize().ok()?)
        {
            return Some(file);
        }
        return None;
    }
    None
}

type Verdict = (State, Precision, &'static str);
const BAD: Verdict = (
    State::Incompatible,
    Precision::Auto,
    "檔案不完整或不是有效的 safetensors",
);
const UNKNOWN: Verdict = (
    State::Review,
    Precision::Auto,
    "未辨識出 H3 影音底模，請核對來源及用途",
);
const OTHER: Verdict = (
    State::Incompatible,
    Precision::Auto,
    "不是 H3 影音底模，請勿當成主模型使用",
);
fn header(file: &Path) -> Option<Value> {
    let mut f = File::open(file).ok()?;
    let bytes = f.metadata().ok()?.len();
    let mut prefix = [0; 8];
    f.read_exact(&mut prefix).ok()?;
    let len = u64::from_le_bytes(prefix);
    if !(2..=32 * 1024 * 1024).contains(&len) || len + 8 >= bytes {
        return None;
    }
    let mut buf = vec![0; len as usize];
    f.read_exact(&mut buf).ok()?;
    let json: Value = serde_json::from_slice(&buf).ok()?;
    let mut ranges = Vec::new();
    for (key, tensor) in json.as_object()? {
        if key == "__metadata__" {
            continue;
        }
        let offsets = tensor["data_offsets"].as_array()?;
        if offsets.len() != 2 {
            return None;
        }
        let (a, b) = (offsets[0].as_u64()?, offsets[1].as_u64()?);
        if b < a || b > bytes - len - 8 {
            return None;
        }
        let n = tensor["shape"]
            .as_array()?
            .iter()
            .try_fold(1_u64, |n, v| n.checked_mul(v.as_u64()?))?;
        let unit = match tensor["dtype"].as_str()? {
            "BOOL" | "U8" | "I8" | "F8_E4M3" | "F8_E5M2" | "F8_E8M0" => 1,
            "F16" | "BF16" | "U16" | "I16" => 2,
            "F32" | "I32" | "U32" => 4,
            "F64" | "U64" | "I64" => 8,
            "F4" | "I4" | "U4" if n % 2 == 0 && n / 2 == b - a => 0,
            _ => return None,
        };
        if unit != 0 && n.checked_mul(unit)? != b - a {
            return None;
        }
        ranges.push((a, b));
    }
    ranges.sort_unstable();
    let mut end = 0;
    for (a, b) in ranges {
        if a != end {
            return None;
        }
        end = b;
    }
    (end == bytes - len - 8).then_some(json)
}
fn classify(file: &Path) -> Verdict {
    let Some(h) = header(file) else { return BAD };
    let meta = &h["__metadata__"];
    let lower = |k: &str| meta[k].as_str().unwrap_or("").to_ascii_lowercase();
    let (family, role, format) = (lower("tela.family"), lower("tela.role"), lower("format"));
    if (!family.is_empty() && family != "h3")
        || (!role.is_empty() && role != "dit")
        || format.contains("relayvsr")
        || format.contains("controlnet")
        || format.contains("qwen3vl")
    {
        return OTHER;
    }
    let get = |key: &str| {
        h.get(key)
            .or_else(|| h.get(format!("model.diffusion_model.{key}")))
            .or_else(|| h.get(format!("diffusion_model.{key}")))
    };
    if h.as_object().unwrap().keys().any(|k| {
        k.starts_with("controlnet_blocks.")
            || k.contains(".controlnet_blocks.")
            || k.ends_with(".lora_down.weight")
            || k.ends_with(".lora_A.weight")
    }) {
        return OTHER;
    }
    let Some(v) = get("video_patch_proj.weight") else {
        return if h.as_object().unwrap().keys().any(|k| {
            k.ends_with("patch_embed.proj.weight") || k.ends_with("input_blocks.0.0.weight")
        }) {
            OTHER
        } else {
            UNKNOWN
        };
    };
    let Some(a) = get("audio_patch_proj.weight") else {
        return OTHER;
    };
    if get("condition_proj.weight").is_none()
        || get("final_layer.video_out.weight").is_none()
        || v["shape"][0].as_u64().unwrap_or(0) == 0
        || v["shape"][0] != a["shape"][0]
    {
        return UNKNOWN;
    }
    let quant = get("blocks.0.attn.qkv_proj.q_weight");
    let raw = get("blocks.0.attn.qkv_proj.weight");
    let kind = quant
        .or(raw)
        .and_then(|x| x["dtype"].as_str())
        .unwrap_or("");
    let precision = if format.contains("nvfp4") || format.contains("fp4") {
        Precision::Nvfp4
    } else if format.contains("w4a") || format.contains("int4") {
        Precision::Int4
    } else if format.contains("w8a") || format.contains("int8") {
        Precision::Int8
    } else if quant.is_some() {
        Precision::Auto
    } else {
        match kind {
            "BF16" => Precision::Bf16,
            "F16" => Precision::Fp16,
            "F32" => Precision::Fp32,
            "I8" => Precision::Int8,
            _ => Precision::Auto,
        }
    };
    if raw.is_none() && quant.is_none() && role != "dit" {
        return UNKNOWN;
    }
    if precision == Precision::Auto {
        return (
            State::Review,
            precision,
            "辨識到 H3，但量化格式未確認，請核對權重",
        );
    }
    (State::Ready, precision, "")
}
type Cache = HashMap<PathBuf, (u64, SystemTime, Verdict)>;
static CACHE: LazyLock<Mutex<Cache>> = LazyLock::new(|| Mutex::new(HashMap::new()));
fn inspect(file: &Path, fresh: bool) -> Verdict {
    let Ok(m) = file.metadata() else { return BAD };
    let Ok(time) = m.modified() else {
        return classify(file);
    };
    if !fresh {
        if let Some(&(len, ts, v)) = CACHE.lock().unwrap_or_else(|e| e.into_inner()).get(file) {
            if len == m.len() && ts == time {
                return v;
            }
        }
    }
    let result = classify(file);
    let mut cache = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    if cache.len() >= 512 {
        cache.clear()
    }
    cache.insert(file.to_owned(), (m.len(), time, result));
    result
}
pub fn verify(root: &Path, models: &Path, name: &str) -> Result<(PathBuf, Precision), String> {
    let p = path(root, models, name).ok_or_else(|| format!("底模不在原處：{name}"))?;
    let (status, format, why) = inspect(&p, true);
    if status != State::Ready {
        return Err(format!("{name}：{why}"));
    }
    Ok((p, format))
}
fn folder_ok(p: &Path) -> bool {
    let Ok(m) = fs::symlink_metadata(p) else {
        return false;
    };
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if m.file_attributes() & 0x400 != 0 {
            return false;
        }
    }
    m.is_dir() && !m.is_symlink()
}
pub fn scan(root: &Path, models: &Path) -> Catalog {
    let preference = read_state(root).checkpoint;
    let mut all: BTreeMap<String, Entry> = BTreeMap::new();
    for (dir, source) in roots(root, models) {
        let mut dirs = vec![(dir.clone(), 0)];
        while let Some((sub, depth)) = dirs.pop() {
            let Ok(files) = fs::read_dir(&sub) else {
                continue;
            };
            for f in files.flatten() {
                let Ok(ty) = f.file_type() else { continue };
                let p = f.path();
                if ty.is_dir() && depth < 8 {
                    if !f.file_name().to_string_lossy().starts_with('.') && folder_ok(&p) {
                        dirs.push((p, depth + 1))
                    }
                    continue;
                }
                if !ty.is_file() {
                    continue;
                }
                let Some(n) = p.strip_prefix(&dir).ok().and_then(Path::to_str) else {
                    continue;
                };
                let name = n.replace('\\', "/");
                if !valid(&name) {
                    continue;
                }
                if let Some(prev) = all.get_mut(&name) {
                    prev.duplicates += 1;
                    continue;
                }
                let (state, precision, reason) = inspect(&p, false);
                // In ComfyUI's shared folder hide unrelated image families.
                if source == "comfy"
                    && state != State::Ready
                    && name != CHECKPOINT
                    && preference.as_deref() != Some(&name)
                    && !["h3", "10eros", "minimax"].iter().any(|s| name.to_lowercase().contains(s))
                {
                    continue;
                }
                all.insert(
                    name.clone(),
                    Entry {
                        name,
                        bytes: f.metadata().map_or(0, |m| m.len()),
                        source,
                        state,
                        precision,
                        reason,
                        control: state == State::Ready && precision.control(),
                        duplicates: 0,
                    },
                );
            }
        }
    }
    let has = |name: &str| all.get(name).is_some_and(|e| e.state == State::Ready);
    let default = preference
        .as_deref()
        .filter(|n| has(n))
        .or_else(|| has(CHECKPOINT).then_some(CHECKPOINT))
        .or_else(|| {
            all.values()
                .find(|e| e.state == State::Ready)
                .map(|e| e.name.as_str())
        })
        .unwrap_or(CHECKPOINT)
        .to_owned();
    all.entry(CHECKPOINT.into()).or_insert_with(|| Entry {
        name: CHECKPOINT.into(),
        source: "standard",
        bytes: 0,
        state: State::Download,
        precision: Precision::Int4,
        control: false,
        reason: "尚未安裝標準底模",
        duplicates: 0,
    });
    Catalog {
        entries: all.into_values().collect(),
        default,
        preference,
    }
}

#[cfg(test)]
pub(crate) fn fixture(file: &Path, precision: &str) {
    let mut map = serde_json::Map::new();
    let mut p = 0_u64;
    for name in [
        "video_patch_proj",
        "audio_patch_proj",
        "condition_proj",
        "final_layer.video_out",
        "blocks.0.attn.qkv_proj",
    ] {
        let n = if precision == "I8" { 1 } else { 2 };
        map.insert(
            format!("{name}.weight"),
            serde_json::json!({"shape":[1],"dtype":precision,"data_offsets":[p,p+n]}),
        );
        p += n;
    }
    let j = serde_json::to_vec(&map).unwrap();
    let mut bytes = (j.len() as u64).to_le_bytes().to_vec();
    bytes.extend(j);
    bytes.resize(bytes.len() + p as usize, 0);
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(file, bytes).unwrap();
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn catalog_has_consistent_precedence_and_excludes_broken_files() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path().join("tela");
        let m = d.path().join("models");
        let base = m.join("tela/diffusion_models");
        let f = "自備/hero.safetensors";
        fixture(&base.join(f), "BF16");
        fixture(&root.join("models/diffusion_models").join(f), "F16");
        fs::write(base.join("bad.safetensors"), b"broken").unwrap();
        let c = scan(&root, &m);
        assert_eq!(c.default, f);
        assert_eq!(c.installed(), [f]);
        let r = c.entries.iter().find(|e| e.name == f).unwrap();
        assert_eq!(r.duplicates, 1);
        assert_eq!(r.precision, Precision::Bf16);
        assert!(r.control);
        assert_eq!(verify(&root, &m, f).unwrap().0, base.join(f));
        assert!(c
            .entries
            .iter()
            .any(|e| e.name == CHECKPOINT && e.state == State::Download));
        for n in [
            "x/../a.safetensors",
            "/x.safetensors",
            r"x\b.safetensors",
            "-x.safetensors",
            "a//b.safetensors",
            "x:/a.safetensors",
        ] {
            assert!(!valid(n), "{n}")
        }
        fs::write(base.join(f), b"modified").unwrap();
        assert!(verify(&root, &m, f).is_err());
    }
}
