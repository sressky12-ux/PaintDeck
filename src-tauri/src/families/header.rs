//! safetensors 與 GGUF 模型檔頭解析。

use super::*;

// ---------------------------------------------------------------- 讀檔頭
/// 檔頭裡有用的 metadata（全部轉小寫；沒有就是空字串）
#[derive(Default)]
pub(super) struct Meta {
    /// modelspec.architecture，例如 stable-diffusion-xl-v1-base、flux-1-dev
    pub(super) arch: String,
    /// modelspec.title
    pub(super) title: String,
    /// modelspec.description
    pub(super) desc: String,
    /// kohya 的 ss_base_model_version，例如 sdxl_base_v1-0、sd_v1
    pub(super) base_ver: String,
    /// kohya 的 ss_sd_model_name（訓練時的底模檔名）
    pub(super) base_name: String,
    /// kohya 的 ss_network_module，例如 networks.lora_flux
    pub(super) net_module: String,
    /// kohya 的 ss_output_name
    pub(super) out_name: String,
    /// ss_tag_frequency 裡有 score_9（Pony 系的標籤）
    pub(super) score9: bool,
    /// GGUF 的 general.architecture
    pub(super) gguf_arch: String,
    /// LTX 的 IC-LoRA（要配參考影片）：檔頭有 reference_downscale_factor
    pub(super) ic_lora: bool,
}

#[derive(Default)]
pub(super) struct Header {
    pub(super) keys: Vec<String>,
    pub(super) meta: Meta,
}

pub(super) fn meta_from_obj(o: &serde_json::Map<String, Value>) -> Meta {
    let s = |k: &str| {
        o.get(k)
            .and_then(Value::as_str)
            .map(str::to_lowercase)
            .unwrap_or_default()
    };
    Meta {
        arch: s("modelspec.architecture"),
        title: s("modelspec.title"),
        desc: s("modelspec.description"),
        base_ver: s("ss_base_model_version"),
        base_name: s("ss_sd_model_name"),
        net_module: s("ss_network_module"),
        out_name: s("ss_output_name"),
        score9: o
            .get("ss_tag_frequency")
            .and_then(Value::as_str)
            .is_some_and(|t| t.contains("score_9")),
        gguf_arch: String::new(),
        ic_lora: o.keys().any(|k| k.ends_with("reference_downscale_factor")),
    }
}

pub fn is_gguf(path: impl AsRef<Path>) -> bool {
    path.as_ref().extension().is_some_and(|ext| ext.eq_ignore_ascii_case("gguf"))
}

/// 內建 SDXL 需同時輸出 MODEL、CLIP 與 VAE，不能用只回傳 MODEL 的 GGUF 載入器。
pub fn supports_image_gguf(family: &str) -> bool {
    matches!(family, ANIMA | QWEN21 | MOSS | KREA2 | MMIMG)
}

pub(super) fn is_safetensors(path: &Path) -> bool {
    let p = path.to_string_lossy().to_lowercase();
    p.ends_with(".safetensors") || p.ends_with(".sft")
}

pub(super) fn read_header(path: &Path) -> io::Result<Header> {
    if is_gguf(path) {
        return gguf_header(path);
    }
    let mut f = File::open(path)?;
    let size = f.metadata()?.len();
    let mut len = [0u8; 8];
    f.read_exact(&mut len)?;
    let n = u64::from_le_bytes(len);
    if n == 0 || n > 200 << 20 || n > size.saturating_sub(8) {
        return Ok(Header::default()); // 檔頭異常大（或比檔案還大）：不是正常的 safetensors
    }
    let mut buf = vec![0u8; n as usize];
    f.read_exact(&mut buf)?;
    let v: Value = serde_json::from_slice(&buf).map_err(io::Error::other)?;
    let Some(o) = v.as_object() else {
        return Ok(Header::default());
    };
    Ok(Header {
        keys: o.keys().filter(|k| *k != "__metadata__").cloned().collect(),
        meta: o
            .get("__metadata__")
            .and_then(Value::as_object)
            .map(meta_from_obj)
            .unwrap_or_default(),
    })
}

// ---------------------------------------------------------------- GGUF（不加套件，自己讀檔頭）
// 格式：GGUF、版本 u32、張量數 u64、KV 數 u64、KV…、張量資訊…（名稱 string、維度數 u32、維度 u64×n、型別 u32、位移 u64）
fn bad_gguf() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "GGUF 格式不對")
}

fn rd_u32(r: &mut BufReader<File>) -> io::Result<u32> {
    let mut b = [0u8; 4];
    r.read_exact(&mut b)?;
    Ok(u32::from_le_bytes(b))
}

fn rd_u64(r: &mut BufReader<File>) -> io::Result<u64> {
    let mut b = [0u8; 8];
    r.read_exact(&mut b)?;
    Ok(u64::from_le_bytes(b))
}

fn skip(r: &mut BufReader<File>, n: u64) -> io::Result<()> {
    r.seek_relative(i64::try_from(n).map_err(|_| bad_gguf())?)
}

/// 讀一個字串；超過 cap 的跳過（回 None）
fn rd_str(r: &mut BufReader<File>, cap: u64) -> io::Result<Option<String>> {
    let n = rd_u64(r)?;
    if n > cap {
        skip(r, n)?;
        return Ok(None);
    }
    let mut b = vec![0u8; n as usize];
    r.read_exact(&mut b)?;
    Ok(Some(String::from_utf8_lossy(&b).into_owned()))
}

fn fixed_size(ty: u32) -> Option<u64> {
    match ty {
        0 | 1 | 7 => Some(1),
        2 | 3 => Some(2),
        4..=6 => Some(4),
        10..=12 => Some(8),
        _ => None,
    }
}

fn skip_value(r: &mut BufReader<File>, ty: u32, depth: u8) -> io::Result<()> {
    match ty {
        8 => {
            let n = rd_u64(r)?;
            skip(r, n)
        }
        9 => {
            if depth > 2 {
                return Err(bad_gguf());
            }
            let (et, n) = (rd_u32(r)?, rd_u64(r)?);
            match et {
                8 | 9 => {
                    if n > 10_000_000 {
                        return Err(bad_gguf());
                    }
                    for _ in 0..n {
                        skip_value(r, et, depth + 1)?;
                    }
                    Ok(())
                }
                _ => skip(
                    r,
                    n.checked_mul(fixed_size(et).ok_or_else(bad_gguf)?)
                        .ok_or_else(bad_gguf)?,
                ),
            }
        }
        _ => skip(r, fixed_size(ty).ok_or_else(bad_gguf)?),
    }
}

pub(super) fn gguf_header(path: &Path) -> io::Result<Header> {
    let mut r = BufReader::new(File::open(path)?);
    let mut magic = [0u8; 4];
    r.read_exact(&mut magic)?;
    if &magic != b"GGUF" {
        return Ok(Header::default());
    }
    if !(2..=3).contains(&rd_u32(&mut r)?) {
        return Ok(Header::default());
    }
    let (n_tensors, n_kv) = (rd_u64(&mut r)?, rd_u64(&mut r)?);
    if n_tensors > 1_000_000 || n_kv > 100_000 {
        return Ok(Header::default());
    }
    let mut h = Header::default();
    for _ in 0..n_kv {
        let key = rd_str(&mut r, 1 << 16)?.ok_or_else(bad_gguf)?;
        let ty = rd_u32(&mut r)?;
        if ty == 8 {
            let v = rd_str(&mut r, 1 << 16)?.unwrap_or_default().to_lowercase();
            match key.as_str() {
                "general.architecture" => h.meta.gguf_arch = v,
                "general.name" => h.meta.title = v,
                _ => {}
            }
        } else {
            skip_value(&mut r, ty, 0)?;
        }
    }
    for _ in 0..n_tensors {
        let name = rd_str(&mut r, 1 << 16)?.ok_or_else(bad_gguf)?;
        let dims = rd_u32(&mut r)?;
        if dims > 8 {
            return Err(bad_gguf());
        }
        skip(&mut r, 8 * u64::from(dims) + 4 + 8)?;
        h.keys.push(name);
    }
    // seek_relative 可跨過 EOF；最後一筆張量描述若只寫了名稱，不能當成有效檔頭。
    if r.stream_position()? > r.get_ref().metadata()?.len() {
        return Err(bad_gguf());
    }
    Ok(h)
}
