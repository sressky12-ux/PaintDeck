//! Virtual installation packs: opaque stable IDs, never accept paths from a client.
use super::{model_summary, ModelFile};
use crate::{graphs, h3};
use serde_json::{json, Value};
use std::sync::LazyLock;

pub(crate) const PE: &str = "qwen3.8_27b_minimax_h3_image_pe_w4a8_gptq.safetensors";
const MODELS: &[(&str, &str)] = &[
    ("w4a8", graphs::MMIMG_DEFAULT_MODEL),
    ("int8", "minimax_h3_image_pruned_int8_convrot.safetensors"),
    ("bf16", "minimax_h3_image_pruned_bf16.safetensors"),
];
const ENCODERS: &[(&str, &str)] = &[
    ("nvfp4", h3::TE),
    ("int8", "qwen3vl_32b_minimax_h3_int8_convrot.safetensors"),
];

pub(crate) struct Recipe {
    id: String,
    model: &'static str,
    encoder: &'static str,
    pe: bool,
    pub(crate) files: Vec<String>,
}

static RECIPES: LazyLock<Vec<Recipe>> = LazyLock::new(|| {
    let mut recipes = Vec::new();
    for &(model, unet) in MODELS {
        for &(encoder, clip) in ENCODERS {
            for pe in [false, true] {
                let mut files = vec![
                    format!("diffusion_models/{unet}"),
                    format!("text_encoders/{clip}"),
                    format!("vae/{}", graphs::MMIMG_VAE),
                ];
                if pe {
                    files.push(format!("text_encoders/{PE}"));
                }
                recipes.push(Recipe {
                    id: format!("mmr_{model}_{encoder}_{}", if pe { "pe" } else { "plain" }),
                    model,
                    encoder,
                    pe,
                    files,
                });
            }
        }
    }
    recipes
});

pub(crate) fn recipe(id: &str) -> Option<&'static Recipe> {
    id.starts_with("mmr_")
        .then(|| RECIPES.iter().find(|r| r.id == id))
        .flatten()
}

pub(super) fn validate(packs: &[String]) -> Result<(), String> {
    let count = packs.iter().filter(|k| recipe(k).is_some()).count();
    if count > 1
        || (count == 1
            && packs
                .iter()
                .any(|k| matches!(k.as_str(), "mmimage" | "mmimage_hq" | "lite_h3image")))
    {
        return Err("MiniMax 圖片請選一種配方，或改選完整離線套組".into());
    }
    Ok(())
}

pub(super) fn choices(all: &[ModelFile], missing: &[ModelFile]) -> Vec<Value> {
    RECIPES.iter().filter_map(|r|{
        let assets:Vec<_>=r.files.iter().map(|p|all.iter().find(|f|f.rel==*p)).collect::<Option<_>>()?;
        let gone:Vec<_>=missing.iter().filter(|f|r.files.contains(&f.rel)).cloned().collect();
        let mut cost=model_summary(&gone);
        cost["parts"]=json!(gone.iter().filter(|f|f.url.is_some()).map(|f|(&f.rel,f.size)).collect::<Vec<_>>());
        cost["tool_bytes"]=json!(0);
        let label=format!("MiniMax Image · {} / {}{}",r.model.to_uppercase(),r.encoder.to_uppercase(),if r.pe {" + PE"} else {""});
        Some(json!({"id":r.id,"label":label,"requires":"","recipe":{"model":r.model,"encoder":r.encoder,"pe":r.pe},
            "assets":assets.iter().map(|f|(&f.rel,f.size)).collect::<Vec<_>>(),
            "files":assets.len(),"total":assets.iter().map(|f|f.size).sum::<u64>(),
            "tool":true,"optional":true,"missing":cost}))
    }).collect()
}

pub(super) fn image_tools(packs: &[String]) -> bool {
    packs.iter().any(|p| {
        !matches!(
            p.as_str(),
            "studio"
                | "tela"
                | "tagger" | "moss_4b" | "moss_v4" | "h3_hq"
                | "pe"
                | "pe_35b"
                | "joy"
                | "moss_loras"
                | "anima_loras"
                | "qwen_loras" | "qwen_turbo_lora"
                | "other"
        )
    })
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::setup::{in_pack, manifest, packs_from};
    #[test]
    fn only_prepare_image_dependencies_when_needed() {
        assert!(!image_tools(&[]));
        assert!(!image_tools(&["pe".into(), "joy".into(), "studio".into()]));
        assert!(image_tools(&["mmr_int8_int8_pe".into()]));
        assert!(image_tools(&["moss_cut".into()]));
    }
    #[test]
    fn twelve_routes_are_closed_under_install_and_repair() {
        let all = manifest(
            &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../resources"),
            "full",
        );
        let choices = choices(&all, &all);
        assert_eq!(choices.len(), 12);
        for row in choices {
            let id = row["id"].as_str().unwrap();
            let selected = packs_from(&json!({"packs":[id,id]})).unwrap();
            assert_eq!(selected, [id]);
            let actual: Vec<_> = all.iter().filter(|f| in_pack(&f.rel, id)).collect();
            assert_eq!(
                actual.len(),
                if row["recipe"]["pe"] == true { 4 } else { 3 }
            );
            assert_eq!(
                actual.iter().map(|f| f.size).sum::<u64>(),
                row["missing"]["bytes"].as_u64().unwrap()
            );
            assert!(actual.iter().all(|f| f.url.is_some() && f.sha256.is_some()));
        }
        assert!(packs_from(&json!({"packs":["mmr_int8_int8_plain","mmimage_hq"]})).is_err());
        assert!(packs_from(&json!({"packs":["mmr_int8_int8_plain","mmr_bf16_int8_pe"]})).is_err());
        assert!(packs_from(&json!({"packs":["mmr_../private"]})).is_err());
    }
}
