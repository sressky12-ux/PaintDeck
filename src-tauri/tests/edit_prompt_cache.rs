//! A text edit must invalidate conditioning, but not the model loaders.
use anima_app::graphs;
use serde_json::json;

#[test]
fn edit_prompt_preserves_loader_keys() {
    let dir = std::env::temp_dir();
    let file = format!("paintdeck_edit_cache_{}.png", std::process::id());
    let path = dir.join(&file);
    image::RgbImage::new(128, 128).save(&path).unwrap();
    for family in ["qwen21", "mmimage"] {
        let make = |prompt: &str| {
            let params = json!({
                "mode":"img2img", "family":family, "model":"main.safetensors",
                "init_image":file, "prompt":prompt, "seed":123, "width":512, "height":512
            });
            graphs::build(&params, &dir, 0).unwrap().0
        };
        let a = make("a sunlit lake");
        let b = make("a moonlit lake");
        for kind in ["UNETLoader", "VAELoader", "CLIPLoader"] {
            let loaders = |graph: &serde_json::Map<String, serde_json::Value>| {
                graph.iter().filter(|(_, n)| n["class_type"] == kind)
                    .map(|(key, n)| (key.clone(), n["inputs"].clone())).collect::<std::collections::BTreeMap<_, _>>()
            };
            let first = loaders(&a);
            assert_eq!(first.len(), 1, "{family} {kind}");
            assert_eq!(first, loaders(&b), "{family} {kind}");
        }
        let encoder = if family == "qwen21" { "TextEncodeQwenImage21" } else { "MiniMaxH3ImageConditioning" };
        assert!(a.iter().any(|(id, n)| n["class_type"] == encoder && n["inputs"] != b[id]["inputs"]), "{family}");
    }
    std::fs::remove_file(path).unwrap();
}
