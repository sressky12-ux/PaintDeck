//! Typed shot inputs. The browser may only supply names returned by the local H3 uploader.
use super::{picture, Shot};
use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
pub(super) struct Media {
    pub(super) items: Vec<Item>,
    pub(super) sound: Sound,
    pub(super) feather: u16,
    pub(super) expand: u16,
    pub(super) invert: bool,
    pub(super) facefix: bool,
    pub(super) denoise: Option<f64>,
    pub(super) controlnet: Option<String>,
    pub(super) strength: Option<f64>,
    pub(super) from: Option<f64>,
    pub(super) until: Option<f64>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Item {
    pub(super) name: String,
    pub(super) role: Role,
}
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub(super) enum Sound {
    #[default]
    Generate,
    Forced,
    Track,
}
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Role {
    Video,
    Audio,
    Dub,
    Canvas,
    Mask,
    Control,
    RefMask,
}

fn clip(key: &str, ext: &str) -> bool {
    let Some(raw) = key.strip_prefix("h3_").and_then(|s| s.strip_suffix(ext)) else {
        return false;
    };
    let hash = if let Some((hash, trim)) = raw.split_once("_t") {
        if trim.is_empty() || trim.len() > 10 || !trim.bytes().all(|b| b.is_ascii_digit()) {
            return false;
        }
        hash
    } else {
        raw.strip_suffix("_full").unwrap_or(raw)
    };
    (1..=128).contains(&hash.len()) && hash.bytes().all(|b| b.is_ascii_hexdigit())
}
impl Media {
    // Tela 0.6.3 rejects W4 control before sampling. Validate the actual selected
    // base as well as the explicit shot (it may inherit the station default).
    pub(super) fn control_model(&self, shot: &Shot, supports_control: bool) -> Result<(), String> {
        if self.count(Role::Control) == 0 {
            return Ok(());
        }
        let quant = shot.tune();
        if !supports_control || !matches!(quant.quant.as_deref(), None | Some("int8" | "bf16")) {
            return Err(
                "動作控制不能使用 4 位元底模，請選 INT8 權重，或用原始權重以 INT8 或 BF16 載入"
                    .into(),
            );
        }
        if shot.loras.iter().any(|l| l.mode.as_deref() == Some("ref")) {
            return Err("動作控制不能同時使用參考壓縮 LoRA".into());
        }
        Ok(())
    }
    fn count(&self, role: Role) -> usize {
        self.items.iter().filter(|i| i.role == role).count()
    }
    pub(super) fn validate(&self, shot: &Shot) -> Result<(), String> {
        use Role::*;
        if self.items.is_empty() || self.items.len() > 36 {
            return Err("請加入 Tela 素材，總計最多 36 件".into());
        }
        for i in &self.items {
            let movie = clip(&i.name, ".mp4");
            let ok = match i.role {
                Video | Dub => movie,
                Audio => clip(&i.name, ".wav"),
                Canvas | Control => movie || picture(&i.name),
                Mask | RefMask => movie || (picture(&i.name) && i.name.ends_with(".png")),
            };
            if !ok {
                return Err("Tela 素材檔名或用途不符，請從素材區重新加入".into());
            }
        }
        if [Canvas, Mask, Dub, Control, RefMask]
            .iter()
            .any(|&r| self.count(r) > 1)
            || self.count(Video) > 16
            || self.count(Audio) > 16
        {
            return Err("原片、畫布、遮罩與控制各限一件；影音參考各最多 16 件".into());
        }
        let n = self.count(Video);
        let a = self.count(Audio);
        if self.sound == Sound::Forced && !(n + a == 1 && !shot.silent) {
            return Err("保留原聲需要一段含聲影片或一段音訊".into());
        }
        if self.sound == Sound::Track && (a != 1 || shot.silent) {
            return Err("外掛聲軌需要一段音訊，不能靜音".into());
        }
        if shot.silent && a > 0 {
            return Err("請移除音訊或取消靜音".into());
        }
        if self.count(Dub) > 0
            && (self.items.len() != 1
                || shot.silent
                || shot.first.is_some()
                || shot.last.is_some()
                || !shot.motion.is_empty()
                || !shot.refs.is_empty()
                || shot.window().is_some())
        {
            return Err("原片補聲只需一段影片，不能同時靜音、分窗、釘幀或加其他參考".into());
        }
        if self.count(Canvas) == 0
            && (self.count(Mask) > 0 || self.denoise.is_some() || self.facefix)
        {
            return Err("遮罩與重繪需先指定畫布".into());
        }
        if self.count(Mask) == 0
            && (self.facefix || self.feather > 0 || self.expand > 0 || self.invert)
        {
            return Err("局部修補需要遮罩".into());
        }
        if self.facefix
            && (shot.first.is_some()
                || shot.last.is_some()
                || shot.pins.iter().any(Option::is_some)
                || shot.custom("--remake") == Some("on"))
        {
            return Err("集中修臉不能搭配首尾幀、釘格或 Viggle Remake".into());
        }
        if (n > 1 || (n > 0 && shot.window().is_some()))
            && (self.count(RefMask) > 0
                || shot
                    .custom("--ref-tokens")
                    .is_some_and(|v| v.starts_with("pcrg")))
        {
            return Err("多段參考影片或分窗影片不可搭配參考遮罩與 PCRG 精簡".into());
        }
        if self.count(RefMask) > 0 {
            // Tela v0.6.3 applies ref_mask to the encoded guide video, not a still sheet.
            if n != 1 {
                return Err("參考遮罩需搭配一段參考影片，不適用靜止圖".into());
            }
            let mode = shot
                .custom("--ref-tokens")
                .unwrap_or("full")
                .split(':')
                .next();
            if !matches!(mode, Some("pcrg" | "codec")) {
                return Err("影片保留遮罩需要 PCRG 或 Codec 精簡".into());
            }
        }
        if self.expand > 256
            || self.feather > 256
            || self.denoise.is_some_and(|v| !(0.001..=1.).contains(&v))
        {
            return Err("重繪或遮罩數值超出範圍".into());
        }
        if self.count(Control) > 0 {
            // Preflight checks explicit flags only. The model is verified from its header
            // when resolving the order, including an inherited or renamed checkpoint.
            self.control_model(shot, true)?;
            if !self
                .controlnet
                .as_deref()
                .is_some_and(crate::tela::model_name)
            {
                return Err("控制畫面要選本機 H3 ControlNet 模型".into());
            }
            let (start, end) = (self.from.unwrap_or(0.), self.until.unwrap_or(1.));
            if !(0.0..=3.0).contains(&self.strength.unwrap_or(1.))
                || !(0.0..=1.0).contains(&start)
                || !(start..=1.0).contains(&end)
                || start == end
            {
                return Err("控制強度或區間無效".into());
            }
            if shot.window().is_some()
                || self.count(Canvas) > 0
                || [
                    "--step-cache",
                    "--ref-cache",
                    "--ref-tokens",
                    "--latent-upscaler",
                ]
                .iter()
                .any(|k| shot.custom(k).is_some())
            {
                return Err("ControlNet 不能與分窗、畫布、快取、參考裁切或兩段放大並用".into());
            }
        }
        if [
            "--canvas",
            "--mask",
            "--control",
            "--controlnet",
            "--facefix",
            "--denoise",
            "--dub",
            "--ref-mask",
        ]
        .iter()
        .any(|k| shot.custom(k).is_some())
        {
            return Err("請勿用自訂參數重複指定 Tela 素材".into());
        }
        Ok(())
    }
    pub(super) fn sound_arg(&self, input: &Path) -> Option<String> {
        match self.sound {
            Sound::Generate => None,
            Sound::Forced => Some("forced".into()),
            Sound::Track => self
                .items
                .iter()
                .find(|i| i.role == Role::Audio)
                .map(|i| input.join(&i.name).to_string_lossy().into_owned()),
        }
    }
    pub(super) fn append(&self, input: &Path, a: &mut Vec<String>) {
        use Role::*;
        for i in &self.items {
            let mut path = input.join(&i.name).to_string_lossy().into_owned();
            let flag = match i.role {
                Audio if self.sound == Sound::Track => continue,
                Video | Audio => "--ref",
                Dub => "--dub",
                Canvas => "--canvas",
                RefMask => "--ref-mask",
                Mask => {
                    if self.invert {
                        path.push_str(":invert")
                    }
                    if self.expand > 0 {
                        path.push_str(&format!(":grow={}", self.expand))
                    }
                    if self.feather > 0 {
                        path.push_str(&format!(":feather={}", self.feather))
                    }
                    "--mask"
                }
                Control => {
                    if let Some(model) = &self.controlnet {
                        a.extend([
                            "--controlnet".into(),
                            format!(
                                "{model}:{}:{}:{}",
                                self.strength.unwrap_or(1.),
                                self.from.unwrap_or(0.),
                                self.until.unwrap_or(1.)
                            ),
                        ]);
                    }
                    "--control"
                }
            };
            a.extend([flag.to_owned(), path]);
        }
        if self.facefix {
            a.push("--facefix".to_owned())
        }
        if let Some(d) = self.denoise {
            a.extend(["--denoise".into(), d.to_string()])
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    fn shot(media: serde_json::Value) -> Shot {
        serde_json::from_value(json!({"ticket":"50b8c38d-14c3-42c8-8ea4-b1f2c7b1f0b1","prompt":"fog lifting","seed":7,"frames":90,"size":"960x544","steps":8,"budget":0,"spark":true,"refs":[],"motion":[],"media":media})).unwrap()
    }
    #[test]
    fn inputs_are_local_and_typed() {
        for name in [
            "../h3_ab.mp4",
            "h3_xx.mp4",
            "h3_ff:2.mp4",
            "h3_a_full.mp4/clip.mp4",
            "h3_c.png",
            "h3_a_t.mp4",
        ] {
            assert!(shot(json!({"items":[{"role":"video","name":name}]}))
                .validate()
                .is_err());
        }
        let s = shot(json!({"sound":"forced","items":[{"role":"video","name":"h3_ae_full.mp4"}]}));
        s.validate().unwrap();
        let a = super::super::shot_args(&s, Path::new("input"));
        assert!(a
            .windows(2)
            .any(|x| x[0] == "--ref" && x[1].ends_with("h3_ae_full.mp4")));
        assert!(a.windows(2).any(|x| x == ["--audio", "forced"]));
    }
    #[test]
    fn control_requires_compatible_weights() {
        let mut s = shot(
            json!({"items":[{"role":"control","name":"h3_1.png"}],"controlnet":"control.safetensors"}),
        );
        use crate::tela::catalog::Precision;
        use super::super::check_precision;
        s.checkpoint = Some("motion-int4.safetensors".into());
        s.validate().unwrap();
        assert!(check_precision(&s, Precision::Int4).unwrap_err().contains("4 位元"));
        s.tune = Some(serde_json::from_value(json!({"quant":"int8"})).unwrap());
        assert!(check_precision(&s, Precision::Int4).is_err());
        check_precision(&s, Precision::Bf16).unwrap(); // file name must not override the header
        s.checkpoint = Some("original-bf16.safetensors".into());
        s.validate().unwrap();
        check_precision(&s, Precision::Bf16).unwrap();
        s.tune = None;
        s.checkpoint = Some("motion-int8.safetensors".into());
        s.validate().unwrap();
        check_precision(&s, Precision::Int8).unwrap();
        assert!(check_precision(&s, Precision::Nvfp4).is_err());
    }
    #[test]
    fn keep_mask_needs_one_pruned_guide_and_no_extra_picture() {
        let m = json!({"role":"ref_mask","name":"h3_ef.png"});
        let v = json!({"role":"video","name":"h3_b_full.mp4"});
        let mut s = shot(json!({"items":[m]}));
        s.refs = vec!["h3_ca.png".into()];
        assert!(s.validate().unwrap_err().contains("一段參考影片"));
        let mut s = shot(json!({"items":[v,m]}));
        assert!(s.validate().unwrap_err().contains("PCRG"));
        s.tune =
            Some(serde_json::from_value(json!({"extra":[["--ref-tokens","pcrg:0.25"]]})).unwrap());
        s.validate().unwrap();
        let args = super::super::shot_args(&s, Path::new("input"));
        assert!(args
            .windows(2)
            .any(|x| x[0] == "--ref-mask" && x[1].ends_with("h3_ef.png")));
        s.media.as_mut().unwrap().items[1].name = "h3_ef_full.mp4".into();
        s.validate().unwrap();
    }
    #[test]
    fn masks_and_dubbing() {
        let mask = json!({"role":"mask","name":"h3_b.png"});
        assert!(shot(json!({"items":[mask]})).validate().is_err());
        let s = shot(
            json!({"items":[{"role":"canvas","name":"h3_d_full.mp4"},mask],"facefix":true,"feather":7,"denoise":0.6}),
        );
        s.validate().unwrap();
        let a = super::super::shot_args(&s, Path::new("input"));
        assert!(a.iter().any(|v| v.ends_with("h3_b.png:feather=7")));
        assert!(a.iter().any(|v| v == "--facefix"));
        let mut s = shot(json!({"items":[{"role":"dub","name":"h3_aa_t100.mp4"}]}));
        s.validate().unwrap();
        s.silent = true;
        assert!(s.validate().is_err());
    }
}
