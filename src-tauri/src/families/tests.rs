use super::*;
use super::header::{Meta, is_safetensors, meta_from_obj, read_header};
use super::classify::{classify, classify_with, sub_of};

use serde_json::json;
use std::sync::atomic::{AtomicUsize, Ordering};

/// 2026-10-31（第一百九十一筆）：站剛開、還不知道模型資料夾時找不到 MOSS 模型檔 → 判成 other → 用 Anima 的文字編碼器跑 MOSS、
/// 報「too many values to unpack」。找不到模型檔要講出來，不能猜成 other
#[test]
fn missing_model_is_reported_not_guessed() {
    let d = std::env::temp_dir().join(format!("anima_missing_model_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(d.join("moss")).unwrap();
    std::fs::write(d.join("moss").join("m.safetensors"), "x").unwrap();
    let roots = vec![d.clone()];
    assert!(missing_model(&roots, "moss\\m.safetensors").is_none());
    assert!(missing_model(&roots, "").is_none()); // 沒選模型：照舊交給後面
    let e = missing_model(&roots, "moss_image_sft_int8_convrot.safetensors").expect("要報找不到");
    assert!(e.contains("moss_image_sft_int8_convrot.safetensors") && e.contains("ComfyUI"), "{e}");
    let _ = std::fs::remove_dir_all(&d);
}

fn s(v: &[&str]) -> Vec<String> {
    v.iter().map(|x| x.to_string()).collect()
}

/// 改版前的判斷（一字不改），拿來對照：Anima／Qwen／MOSS 的結果不能變
fn legacy_classify(keys: &[String]) -> &'static str {
    if keys
        .iter()
        .any(|k| k.contains("shared_block_modulation") || k.contains(".proj.ffn_up_gate"))
    {
        MOSS
    } else if keys
        .iter()
        .any(|k| k.contains("txt_in.text_norm") || k.contains("transformer_blocks"))
    {
        QWEN21
    } else if keys.iter().any(|k| {
        k.contains("llm_adapter")
            || k.contains("adaln_modulation")
            || k.contains(".blocks.")
            || k.starts_with("blocks.")
            || k.starts_with("lora_unet_blocks_")
    }) {
        ANIMA
    } else {
        OTHER
    }
}

fn meta(pairs: &[(&str, &str)]) -> Meta {
    let o: serde_json::Map<String, Value> = pairs
        .iter()
        .map(|(k, v)| (k.to_string(), json!(v)))
        .collect();
    meta_from_obj(&o)
}

// ------------------------------------------------ 舊家族：結果不能變
#[test]
fn classify_keys() {
    assert_eq!(
        classify(&s(&["transformer_blocks.0.attn.to_q.weight"])),
        QWEN21
    );
    assert_eq!(
        classify(&s(&[
            "lora_unet_blocks_3_self_attn_q_proj.lora_down.weight"
        ])),
        ANIMA
    );
    assert_eq!(classify(&s(&["net.llm_adapter.x"])), ANIMA);
    assert_eq!(
        classify(&s(&[
            "text_embedder.blocks.0.attn.weight",
            "shared_block_modulation.weight",
            "layers.0.proj.ffn_up_gate.weight"
        ])),
        MOSS
    );
    assert_eq!(
        classify(&s(&[
            "diffusion_model.layers.3.proj.ffn_up_gate.lora_A.weight"
        ])),
        MOSS
    );
    // 只有一個 input_blocks.0：看不出是 SD1.x 還是 SDXL，維持 other
    assert_eq!(
        classify(&s(&["model.diffusion_model.input_blocks.0"])),
        OTHER
    );
}

#[test]
fn civitai_base_model_fills_unknown_lora_family() {
    assert_eq!(from_base_model("Anima"), Some(ANIMA));
    assert_eq!(from_base_model("MOSS Image"), Some(MOSS));
    assert_eq!(from_base_model("Qwen Image 2.1"), Some(QWEN21));
    // Qwen-Image 第一代跟 2.1 架構不同，不能猜成 2.1；影片模型維持 other
    assert_eq!(from_base_model("Qwen"), None);
    assert_eq!(from_base_model("LTXV 2.3"), None);
    // 檔案找不到（看不出家族）時才用 Civitai 的底模
    let roots = vec![std::env::temp_dir().join("no_such_lora_root_20261028")];
    assert_eq!(lora_family(&roots, "x.safetensors", Some(&json!({"base_model": "MOSS Image"}))), MOSS);
    // 2026-11-06 起 SDXL 是內建家族：C 站寫 SDXL 1.0／Pony／Illustrious／NoobAI 都算 sdxl
    assert_eq!(lora_family(&roots, "x.safetensors", Some(&json!({"base_model": "SDXL 1.0"}))), SDXL);
    assert_eq!(from_base_model("Illustrious"), Some(SDXL));
    assert_eq!(from_base_model("SD 1.5"), None);
    assert_eq!(lora_family(&roots, "x.safetensors", None), OTHER);
}

#[test]
fn moss_lora_other_formats() {
    // kohya 底線版、只練注意力層（沒有 ffn_up_gate）的 MOSS LoRA：以前認成 other，助手和選單都看不到
    assert_eq!(classify(&s(&["lora_unet_layers_0_proj_ffn_up_gate.lora_down.weight"])), MOSS);
    assert_eq!(classify(&s(&["lora_unet_layers_12_proj_qkv.lora_up.weight", "lora_unet_layers_12_proj_o.alpha"])), MOSS);
    assert_eq!(classify(&s(&["transformer.layers.4.proj.q.lora_A.weight", "transformer.layers.4.proj.v.lora_B.weight"])), MOSS);
    // 文字編碼器 LoRA（layers.N.self_attn.q_proj）不能被認成 MOSS
    assert_eq!(classify(&s(&["model.layers.0.self_attn.q_proj.lora_A.weight"])), OTHER);
}

#[test]
fn krea2_model_and_lora_formats() {
    // 主模型（Comfy-Org/Krea-2 的 ComfyUI 版）：blocks.N 跟 Anima 撞名，靠 txtfusion、attn.wq 認
    assert_eq!(classify(&s(&["first.weight", "txtfusion.projector.weight", "blocks.0.attn.wq.weight", "blocks.0.mlp.gate.weight"])), KREA2);
    // ComfyUI 原生名稱的 LoRA、kohya 底線版、diffusers 版（transformer_blocks 跟 Qwen 撞名）
    assert_eq!(classify(&s(&["diffusion_model.blocks.3.attn.wq.lora_A.weight", "diffusion_model.blocks.3.attn.wk.lora_B.weight"])), KREA2);
    assert_eq!(classify(&s(&["lora_unet_blocks_3_attn_wv.lora_down.weight"])), KREA2);
    assert_eq!(classify(&s(&["transformer.transformer_blocks.0.attn.to_q.lora_A.weight", "transformer.transformer_blocks.0.attn.to_gate.lora_A.weight"])), KREA2);
    assert_eq!(classify(&s(&["transformer_blocks.5.ff.up.lora_A.weight"])), KREA2);
    // 舊的不能被搶走：Anima 的 self_attn.q_proj、Flux diffusers 的 ff.net、Qwen 的 attn.to_q
    assert_eq!(classify(&s(&["lora_unet_blocks_3_self_attn_q_proj.lora_down.weight"])), ANIMA);
    assert_eq!(classify(&s(&["transformer_blocks.0.attn.to_q.weight"])), QWEN21);
    assert_eq!(classify(&s(&["single_transformer_blocks.0.attn.to_q.weight", "transformer_blocks.0.ff.net.0.proj.weight"])), FLUX);
    assert_eq!(from_base_model("Krea 2 Turbo"), Some(KREA2));
    assert_eq!(from_base_model("Flux.1 Krea"), None);
}

#[test]
fn old_families_match_legacy_on_corpus() {
    let corpus: Vec<(&str, Vec<String>)> = vec![
        (
            ANIMA,
            s(&[
                "net.blocks.0.self_attn.q_proj.weight",
                "net.x_embedder.proj.1.weight",
                "net.llm_adapter.blocks.0.cross_attn.q_proj.weight",
            ]),
        ),
        (
            ANIMA,
            s(&[
                "blocks.0.adaln_modulation_self_attn.1.weight",
                "t_embedder.1.linear_1.weight",
            ]),
        ),
        (
            ANIMA,
            s(&[
                "lora_unet_blocks_3_self_attn_q_proj.lora_down.weight",
                "lora_unet_blocks_3_mlp_layer1.lora_up.weight",
            ]),
        ),
        (
            ANIMA,
            s(&["diffusion_model.net.blocks.12.cross_attn.k_proj.lora_A.weight"]),
        ),
        (
            ANIMA,
            s(&["lora_unet_llm_adapter_blocks_0_self_attn_q_proj.lora_down.weight"]),
        ),
        (
            QWEN21,
            s(&[
                "transformer_blocks.0.attn.to_q.weight",
                "txt_in.text_norm.weight",
                "img_in.weight",
            ]),
        ),
        (
            QWEN21,
            s(&["diffusion_model.transformer_blocks.5.attn.add_q_proj.lora_A.weight"]),
        ),
        (
            QWEN21,
            s(&[
                "lora_unet_transformer_blocks_3_attn_to_q.lora_down.weight",
                "lora_unet_transformer_blocks_3_img_mlp_net_0_proj.lora_up.weight",
            ]),
        ),
        (
            QWEN21,
            s(&[
                "transformer_blocks.2.img_mod.1.weight",
                "transformer_blocks.2.txt_mlp.net.2.weight",
                "txt_norm.weight",
                "proj_out.weight",
            ]),
        ),
        (QWEN21, s(&["txt_in.text_norm.weight"])),
        (
            MOSS,
            s(&[
                "shared_block_modulation.weight",
                "layers.0.proj.ffn_up_gate.weight",
            ]),
        ),
        (
            MOSS,
            s(&[
                "diffusion_model.layers.3.proj.ffn_up_gate.lora_A.weight",
                "text_embedder.blocks.0.attn.weight",
            ]),
        ),
        (
            MOSS,
            s(&[
                "layers.0.attn.q.weight",
                "shared_block_modulation.weight",
                "blocks.0.x",
            ]),
        ),
        (OTHER, s(&["conv_in.weight", "something.else"])),
        (OTHER, s(&[])),
    ];
    for (want, keys) in &corpus {
        assert_eq!(legacy_classify(keys), *want, "legacy {keys:?}");
        assert_eq!(classify(keys), *want, "new {keys:?}");
        if *want != OTHER {
            let sdxl_meta = meta(&[
                ("modelspec.architecture", "stable-diffusion-xl-v1-base"),
                ("ss_base_model_version", "sdxl_base_v1-0"),
            ]);
            assert_eq!(
                classify_with(keys, Some(&sdxl_meta)),
                *want,
                "metadata 不能蓋掉 {keys:?}"
            );
        }
    }
}

// ------------------------------------------------ SD 1.5
#[test]
fn sd15_checkpoint_and_unet() {
    let ckpt = s(&[
        "model.diffusion_model.time_embed.0.weight",
        "model.diffusion_model.input_blocks.0.0.weight",
        "model.diffusion_model.input_blocks.1.1.transformer_blocks.0.attn1.to_q.weight",
        "model.diffusion_model.input_blocks.11.0.in_layers.0.weight",
        "model.diffusion_model.middle_block.1.transformer_blocks.0.attn2.to_k.weight",
        "model.diffusion_model.output_blocks.11.1.transformer_blocks.0.ff.net.2.weight",
        "cond_stage_model.transformer.text_model.embeddings.token_embedding.weight",
        "first_stage_model.encoder.conv_in.weight",
    ]);
    assert_eq!(classify(&ckpt), SD15);
    // UNet 單檔（沒有 model.diffusion_model. 前綴、沒有文字編碼器）
    assert_eq!(
        classify(&s(&[
            "input_blocks.1.1.transformer_blocks.0.attn1.to_q.weight",
            "input_blocks.0.0.weight"
        ])),
        SD15
    );
    assert_eq!(
        classify(&s(&["input_blocks.10.0.in_layers.0.weight"])),
        SD15
    );
    // SD2.x（OpenCLIP 文字端）算同一組
    assert_eq!(
        classify(&s(&[
            "cond_stage_model.model.transformer.resblocks.0.attn.in_proj_weight",
            "model.diffusion_model.input_blocks.1.1.proj_in.weight"
        ])),
        SD15
    );
    // SD2 系的改版（SD2 unCLIP、SDPose）多一個 label_emb：結構（input_blocks 到 11）比 label_emb 可靠，仍是 SD1.x 一組
    assert_eq!(
        classify(&s(&[
            "model.diffusion_model.label_emb.0.0.weight",
            "model.diffusion_model.input_blocks.11.0.in_layers.0.weight",
            "model.diffusion_model.input_blocks.1.1.transformer_blocks.0.attn1.to_q.weight"
        ])),
        SD15
    );
}

#[test]
fn sd15_loras() {
    // kohya：diffusers 命名＋單一文字編碼器
    let kohya = s(&[
        "lora_unet_down_blocks_0_attentions_0_transformer_blocks_0_attn1_to_k.lora_down.weight",
        "lora_unet_down_blocks_0_attentions_0_transformer_blocks_0_attn1_to_k.lora_up.weight",
        "lora_unet_mid_block_attentions_0_transformer_blocks_0_attn2_to_v.lora_down.weight",
        "lora_unet_up_blocks_3_attentions_2_transformer_blocks_0_ff_net_2.lora_up.weight",
        "lora_te_text_model_encoder_layers_0_self_attn_q_proj.lora_down.weight",
    ]);
    assert_eq!(classify(&kohya), SD15);
    // 只有文字編碼器
    assert_eq!(
        classify(&s(&[
            "lora_te_text_model_encoder_layers_11_mlp_fc2.lora_up.weight"
        ])),
        SD15
    );
    // 只有 UNet、沒有文字編碼器，靠 down_blocks.3／up_blocks.2.attentions
    assert_eq!(
        classify(&s(&[
            "lora_unet_down_blocks_3_resnets_0_conv1.lora_down.weight"
        ])),
        SD15
    );
    assert_eq!(
        classify(&s(&[
            "lora_unet_up_blocks_2_attentions_1_proj_in.lora_down.weight"
        ])),
        SD15
    );
    // diffusers／PEFT
    assert_eq!(
        classify(&s(&[
            "unet.down_blocks.0.attentions.0.transformer_blocks.0.attn1.to_q.lora_A.weight",
            "text_encoder.text_model.encoder.layers.0.self_attn.q_proj.lora_A.weight"
        ])),
        SD15
    );
    // LyCORIS（LoKr、LoHa）
    assert_eq!(
        classify(&s(&[
            "lora_unet_down_blocks_0_attentions_0_transformer_blocks_0_attn1_to_k.lokr_w1",
            "lora_te_text_model_encoder_layers_0_mlp_fc1.hada_w1_a"
        ])),
        SD15
    );
}

// ------------------------------------------------ SDXL
#[test]
fn sdxl_checkpoint_and_unet() {
    let ckpt = s(&[
        "model.diffusion_model.time_embed.0.weight",
        "model.diffusion_model.label_emb.0.0.weight",
        "model.diffusion_model.input_blocks.4.1.transformer_blocks.1.attn1.to_q.weight",
        "model.diffusion_model.middle_block.1.transformer_blocks.9.ff.net.2.weight",
        "model.diffusion_model.output_blocks.8.0.in_layers.0.weight",
        "conditioner.embedders.0.transformer.text_model.embeddings.token_embedding.weight",
        "conditioner.embedders.1.model.transformer.resblocks.0.attn.in_proj_weight",
        "first_stage_model.decoder.conv_in.weight",
    ]);
    // 這種檔案有 transformer_blocks，舊規則會誤認成 Qwen
    assert_eq!(legacy_classify(&ckpt), QWEN21);
    assert_eq!(classify(&ckpt), SDXL);
    // Pony／Illustrious／NoobAI 都是這個架構，一樣認 SDXL；refiner 只有 embedders.0
    assert_eq!(
        classify(&s(&[
            "conditioner.embedders.0.model.transformer.resblocks.0.attn.in_proj_weight",
            "model.diffusion_model.input_blocks.1.0.in_layers.0.weight"
        ])),
        SDXL
    );
    // UNet 單檔
    assert_eq!(
        classify(&s(&[
            "label_emb.0.0.weight",
            "input_blocks.4.1.transformer_blocks.0.attn1.to_q.weight"
        ])),
        SDXL
    );
    // 只有深度證據：input_blocks.4 以後有 transformer_blocks.1
    assert_eq!(
        classify(&s(&[
            "input_blocks.5.1.transformer_blocks.1.attn1.to_q.weight"
        ])),
        SDXL
    );
    // diffusers 格式的 UNet
    assert_eq!(
        classify(&s(&[
            "add_embedding.linear_1.weight",
            "down_blocks.1.attentions.0.transformer_blocks.0.attn1.to_q.weight"
        ])),
        SDXL
    );
}

#[test]
fn sdxl_loras() {
    let kohya = s(&[
        "lora_unet_input_blocks_4_1_transformer_blocks_0_attn1_to_k.lora_down.weight",
        "lora_unet_input_blocks_4_1_transformer_blocks_0_attn1_to_k.lora_up.weight",
        "lora_unet_middle_block_1_transformer_blocks_5_ff_net_2.lora_down.weight",
        "lora_te1_text_model_encoder_layers_0_self_attn_q_proj.lora_down.weight",
        "lora_te2_text_model_encoder_layers_0_self_attn_q_proj.lora_down.weight",
    ]);
    assert_eq!(classify(&kohya), SDXL);
    // 只訓練 UNet（kohya --network_train_unet_only），靠 transformer_blocks_1 以後
    assert_eq!(
        classify(&s(&[
            "lora_unet_input_blocks_7_1_transformer_blocks_3_attn2_to_q.lora_down.weight"
        ])),
        SDXL
    );
    // 只訓練文字編碼器
    assert_eq!(
        classify(&s(&[
            "lora_te2_text_model_encoder_layers_5_mlp_fc1.lora_up.weight"
        ])),
        SDXL
    );
    // LyCORIS／LoKr：output_blocks.0.1 只有 SDXL 有
    assert_eq!(
        classify(&s(&[
            "lora_unet_output_blocks_0_1_transformer_blocks_0_attn1_to_k.lokr_w1",
            "lora_unet_output_blocks_0_1_transformer_blocks_0_attn1_to_k.lokr_w2"
        ])),
        SDXL
    );
    // diffusers 命名的 SDXL LoRA：up_blocks.0 有注意力、深度 2 以上
    assert_eq!(classify(&s(&["lora_unet_up_blocks_0_attentions_0_transformer_blocks_0_attn1_to_k.lora_down.weight"])), SDXL);
    assert_eq!(classify(&s(&["lora_unet_down_blocks_1_attentions_0_transformer_blocks_1_attn1_to_k.lora_down.weight"])), SDXL);
    // PEFT／diffusers
    assert_eq!(
        classify(&s(&[
            "unet.up_blocks.0.attentions.0.transformer_blocks.0.attn1.to_q.lora_A.weight",
            "text_encoder_2.text_model.encoder.layers.0.self_attn.q_proj.lora_A.weight"
        ])),
        SDXL
    );
    // 原始 UNet 命名、沒有決定性證據：kohya 只會這樣訓練 SDXL
    assert_eq!(
        classify(&s(&[
            "lora_unet_input_blocks_4_1_transformer_blocks_0_attn1_to_q.lora_down.weight",
            "lora_unet_output_blocks_3_1_transformer_blocks_0_attn1_to_q.lora_down.weight"
        ])),
        SDXL
    );
    // 反例：舊規則誤認成 Qwen
    assert_eq!(legacy_classify(&kohya), QWEN21);
}

// ------------------------------------------------ Flux
#[test]
fn flux_models_and_loras() {
    let bfl = s(&[
        "img_in.weight",
        "time_in.in_layer.weight",
        "guidance_in.in_layer.weight",
        "double_blocks.0.img_attn.qkv.weight",
        "double_blocks.0.img_mod.lin.weight",
        "double_blocks.18.txt_mlp.2.weight",
        "single_blocks.0.linear1.weight",
        "single_blocks.0.modulation.lin.weight",
        "single_blocks.37.linear2.weight",
        "final_layer.adaLN_modulation.1.weight",
    ]);
    assert_eq!(classify(&bfl), FLUX);
    // checkpoint 版（fp8 整合包）
    let all_in_one: Vec<String> = bfl
        .iter()
        .map(|k| format!("model.diffusion_model.{k}"))
        .chain(s(&[
            "vae.decoder.conv_in.weight",
            "text_encoders.t5xxl.transformer.encoder.block.0.layer.0.SelfAttention.q.weight",
        ]))
        .collect();
    assert_eq!(classify(&all_in_one), FLUX);
    // schnell：沒有 guidance_in；Chroma：沒有 img_mod
    assert_eq!(
        classify(&s(&[
            "double_blocks.0.img_attn.qkv.weight",
            "single_blocks.0.linear1.weight"
        ])),
        FLUX
    );
    // LoRA：kohya、ComfyUI／BFL、XLabs
    assert_eq!(
        classify(&s(&[
            "lora_unet_double_blocks_0_img_attn_qkv.lora_down.weight",
            "lora_unet_single_blocks_7_linear1.lora_up.weight",
            "lora_te1_text_model_encoder_layers_0_mlp_fc1.lora_down.weight"
        ])),
        FLUX
    );
    assert_eq!(
        classify(&s(&[
            "diffusion_model.double_blocks.0.img_attn.qkv.lora_A.weight",
            "diffusion_model.single_blocks.3.linear2.lora_B.weight"
        ])),
        FLUX
    );
    assert_eq!(
        classify(&s(&["double_blocks.0.processor.qkv_lora1.down.weight"])),
        FLUX
    );
    assert_eq!(
        classify(&s(&["lora_unet_single_blocks_7_linear1.lokr_w1"])),
        FLUX
    );
    // diffusers／ai-toolkit：舊規則誤認成 Qwen
    let diffusers = s(&[
        "transformer.single_transformer_blocks.0.attn.to_k.lora_A.weight",
        "transformer.transformer_blocks.0.attn.to_q.lora_A.weight",
    ]);
    assert_eq!(legacy_classify(&diffusers), QWEN21);
    assert_eq!(classify(&diffusers), FLUX);
    assert_eq!(
        classify(&s(&[
            "lora_transformer_single_transformer_blocks_0_attn_to_k.lora_down.weight"
        ])),
        FLUX
    );
    // diffusers 只訓練雙流區塊：ff_context 是 Flux／SD3 才有，Qwen-Image 沒有
    assert_eq!(
        classify(&s(&[
            "transformer.transformer_blocks.3.ff_context.net.0.proj.lora_A.weight",
            "transformer.transformer_blocks.3.attn.to_q.lora_A.weight"
        ])),
        FLUX
    );
    // diffusers 完整模型
    assert_eq!(
        classify(&s(&[
            "x_embedder.weight",
            "context_embedder.weight",
            "transformer_blocks.0.norm1_context.linear.weight",
            "single_transformer_blocks.0.attn.to_q.weight"
        ])),
        FLUX
    );
}

#[test]
fn flux_lookalikes_are_not_flux() {
    // HunyuanVideo：double_blocks／single_blocks 同名，但 mod／mlp／refiner 的名字不同，區塊也比較多
    let hy = s(&[
        "double_blocks.0.img_attn_qkv.weight",
        "double_blocks.0.img_mod.linear.weight",
        "txt_in.individual_token_refiner.blocks.0.self_attn_qkv.weight",
        "single_blocks.0.modulation.linear.weight",
    ]);
    assert_ne!(classify(&hy), FLUX);
    assert_eq!(classify(&hy), legacy_classify(&hy));
    assert_eq!(
        classify(&s(&[
            "lora_unet_double_blocks_0_img_attn_qkv.lora_down.weight",
            "lora_unet_double_blocks_19_img_attn_qkv.lora_down.weight"
        ])),
        OTHER
    );
    assert_eq!(
        classify(&s(&["lora_unet_single_blocks_39_linear1.lora_down.weight"])),
        OTHER
    );
    // Flux.2
    assert_eq!(
        classify(&s(&[
            "double_blocks.0.img_attn.qkv.weight",
            "double_stream_modulation_img.lin.weight",
            "single_stream_modulation.lin.weight"
        ])),
        OTHER
    );
    // HiDream 的名字是 double_stream_blocks
    assert_eq!(
        classify(&s(&["double_stream_blocks.0.block.attn1.to_q.weight"])),
        OTHER
    );
}

// ------------------------------------------------ SD3
#[test]
fn sd3_models_and_loras() {
    let m = s(&[
        "model.diffusion_model.joint_blocks.0.x_block.attn.qkv.weight",
        "model.diffusion_model.joint_blocks.0.context_block.attn.qkv.weight",
        "model.diffusion_model.x_embedder.proj.weight",
        "model.diffusion_model.context_embedder.weight",
        "model.diffusion_model.y_embedder.mlp.0.weight",
        "model.diffusion_model.final_layer.adaLN_modulation.1.weight",
        "text_encoders.clip_g.transformer.text_model.encoder.layers.0.self_attn.k_proj.weight",
        "first_stage_model.decoder.conv_in.weight",
    ]);
    assert_eq!(classify(&m), SD3);
    assert_eq!(
        classify(&s(&["joint_blocks.3.x_block.attn2.qkv.weight"])),
        SD3
    );
    assert_eq!(
        classify(&s(&[
            "lora_unet_joint_blocks_4_x_block_attn_qkv.lora_down.weight",
            "lora_te1_text_model_encoder_layers_0_mlp_fc1.lora_down.weight",
            "lora_te2_text_model_encoder_layers_0_mlp_fc1.lora_down.weight"
        ])),
        SD3
    );
    assert_eq!(
        classify(&s(&[
            "diffusion_model.joint_blocks.4.context_block.attn.proj.lora_A.weight"
        ])),
        SD3
    );
    // diffusers 格式：pos_embed 或區塊編號超過 Flux 的 19 個
    assert_eq!(
        classify(&s(&[
            "pos_embed.proj.weight",
            "context_embedder.weight",
            "transformer_blocks.0.ff_context.net.0.proj.weight"
        ])),
        SD3
    );
    assert_eq!(
        classify(&s(&[
            "transformer.transformer_blocks.21.attn.to_q.lora_A.weight",
            "transformer.transformer_blocks.21.ff_context.net.0.proj.lora_A.weight"
        ])),
        SD3
    );
}

#[test]
fn unknown_things_stay_other() {
    // VAE：decoder.up_blocks.3／encoder.down_blocks.3 不是 SD1.x 的 UNet
    assert_eq!(
        classify(&s(&[
            "decoder.up_blocks.3.resnets.0.conv1.weight",
            "encoder.down_blocks.3.resnets.0.conv1.weight",
            "decoder.mid_block.attentions.0.group_norm.weight"
        ])),
        OTHER
    );
    // diffusers 的 ControlNet 零卷積
    assert_eq!(
        classify(&s(&[
            "controlnet_down_blocks.3.weight",
            "controlnet_cond_embedding.conv_in.weight"
        ])),
        OTHER
    );
    // 單獨一個 mid_block：看不出是 SD1.x 還是 SDXL
    assert_eq!(
        classify(&s(&[
            "lora_unet_mid_block_attentions_0_transformer_blocks_0_attn2_to_k.lora_down.weight"
        ])),
        OTHER
    );
    assert_eq!(classify(&s(&["conv_in.weight"])), OTHER);
    assert_eq!(classify(&[]), OTHER);
}

// ------------------------------------------------ metadata
#[test]
fn metadata_only_fills_in_when_weights_are_ambiguous() {
    let ambiguous = s(&[
        "lora_unet_mid_block_attentions_0_transformer_blocks_0_attn2_to_k.lora_down.weight",
    ]);
    assert_eq!(classify(&ambiguous), OTHER);
    let with = |pairs: &[(&str, &str)]| classify_with(&ambiguous, Some(&meta(pairs)));
    assert_eq!(
        with(&[("modelspec.architecture", "stable-diffusion-xl-v1-base/lora")]),
        SDXL
    );
    assert_eq!(
        with(&[("modelspec.architecture", "stable-diffusion-v1")]),
        SD15
    );
    assert_eq!(
        with(&[("modelspec.architecture", "stable-diffusion-v2-768-v")]),
        SD15
    );
    assert_eq!(with(&[("modelspec.architecture", "flux-1-dev")]), FLUX);
    assert_eq!(
        with(&[("modelspec.architecture", "flux-1-schnell/lora")]),
        FLUX
    );
    assert_eq!(
        with(&[("modelspec.architecture", "stable-diffusion-3-medium")]),
        SD3
    );
    assert_eq!(with(&[("modelspec.architecture", "flux-2-dev")]), OTHER);
    assert_eq!(with(&[("ss_base_model_version", "sdxl_base_v1-0")]), SDXL);
    assert_eq!(with(&[("ss_base_model_version", "sd_v1")]), SD15);
    assert_eq!(with(&[("ss_base_model_version", "sd_v2")]), SD15);
    assert_eq!(with(&[("ss_base_model_version", "flux1")]), FLUX);
    assert_eq!(with(&[("ss_network_module", "networks.lora_flux")]), FLUX);
    assert_eq!(with(&[("ss_network_module", "networks.lora_sd3")]), SD3);
    assert_eq!(with(&[("ss_base_model_version", "unknown")]), OTHER);
    assert_eq!(with(&[]), OTHER);
    // 權重名稱看得出來的，以權重為準（metadata 寫錯也不聽）
    let sdxl =
        s(&["lora_unet_input_blocks_4_1_transformer_blocks_1_attn1_to_k.lora_down.weight"]);
    assert_eq!(
        classify_with(&sdxl, Some(&meta(&[("ss_base_model_version", "sd_v1")]))),
        SDXL
    );
    // Anima／Qwen／MOSS 不會被 metadata 蓋掉
    let anima = s(&["lora_unet_blocks_3_self_attn_q_proj.lora_down.weight"]);
    assert_eq!(
        classify_with(
            &anima,
            Some(&meta(&[("ss_base_model_version", "sdxl_base_v1-0")]))
        ),
        ANIMA
    );
    let qwen = s(&["lora_unet_transformer_blocks_3_attn_to_q.lora_down.weight"]);
    assert_eq!(
        classify_with(
            &qwen,
            Some(&meta(&[("modelspec.architecture", "flux-1-dev")]))
        ),
        QWEN21
    );
}

#[test]
fn sublabels_from_metadata() {
    let sub = |pairs: &[(&str, &str)]| sub_of(&meta(pairs));
    assert_eq!(
        sub(&[("modelspec.title", "waiIllustriousSDXL_v140")]),
        Some("Illustrious")
    );
    assert_eq!(
        sub(&[("ss_sd_model_name", "illustriousXL_v01.safetensors")]),
        Some("Illustrious")
    );
    assert_eq!(
        sub(&[(
            "ss_sd_model_name",
            "noobaiXLNAIXL_vPred10Version.safetensors"
        )]),
        Some("NoobAI")
    );
    assert_eq!(
        sub(&[("modelspec.title", "NoobAI-XL (Illustrious based)")]),
        Some("NoobAI")
    );
    assert_eq!(
        sub(&[(
            "ss_sd_model_name",
            "ponyDiffusionV6XL_v6StartWithThisOne.safetensors"
        )]),
        Some("Pony")
    );
    assert_eq!(
        sub(&[("modelspec.description", "A PDXL lora")]),
        Some("Pony")
    );
    assert_eq!(
        sub(&[("ss_sd_model_name", "animagine-xl-3.1.safetensors")]),
        Some("Animagine")
    );
    assert_eq!(sub(&[("modelspec.title", "Noob_AI XL")]), Some("NoobAI"));
    // 標題優先於底模檔名
    assert_eq!(
        sub(&[
            ("modelspec.title", "my Pony lora"),
            ("ss_sd_model_name", "illustriousXL_v01.safetensors")
        ]),
        Some("Pony")
    );
    // ponytail 不是 Pony
    assert_eq!(
        sub(&[("modelspec.description", "girl with a ponytail")]),
        None
    );
    // 都沒寫：看標籤統計有沒有 score_9
    assert_eq!(
        sub(&[(
            "ss_tag_frequency",
            "{\"img\": {\"score_9\": 100, \"1girl\": 90}}"
        )]),
        Some("Pony")
    );
    assert_eq!(
        sub(&[
            ("modelspec.title", "my lora"),
            ("ss_tag_frequency", "{\"img\": {\"1girl\": 90}}")
        ]),
        None
    );
    assert_eq!(sub(&[]), None);
}

// ------------------------------------------------ 讀檔（用暫存檔，不碰使用者的模型資料夾）
struct Tmp(PathBuf);
impl Tmp {
    fn new(name: &str, bytes: &[u8]) -> Tmp {
        static N: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "anima_families_{}_{}",
            std::process::id(),
            N.fetch_add(1, Ordering::SeqCst)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join(name);
        std::fs::write(&p, bytes).unwrap();
        Tmp(p)
    }
    fn path(&self) -> &Path {
        &self.0
    }
}
impl Drop for Tmp {
    fn drop(&mut self) {
        if let Some(d) = self.0.parent() {
            let _ = std::fs::remove_dir_all(d);
        }
    }
}

fn safetensors(keys: &[&str], meta: Option<Value>) -> Vec<u8> {
    let mut h = serde_json::Map::new();
    if let Some(m) = meta {
        h.insert("__metadata__".into(), m);
    }
    for k in keys {
        h.insert(
            k.to_string(),
            json!({"dtype": "F16", "shape": [0], "data_offsets": [0, 0]}),
        );
    }
    let body = serde_json::to_vec(&Value::Object(h)).unwrap();
    let mut out = (body.len() as u64).to_le_bytes().to_vec();
    out.extend(body);
    out
}

#[test]
fn mmimage_header() {
    let mut keys = vec!["video_patch_proj.weight", "condition_proj.weight", "blocks.0.attn.qkv_proj.weight"];
    let image = Tmp::new("a.safetensors", &safetensors(&keys, None));
    assert_eq!(detect(image.path()), "mmimage");
    keys.push("audio_patch_proj.weight");
    let video = Tmp::new("b.safetensors", &safetensors(&keys, None));
    assert_eq!(detect(video.path()), OTHER);
}

#[test]
fn is_ltx_of_reads_file_headers() {
    let ltx = Tmp::new("ltx_move.safetensors", &safetensors(&["diffusion_model.transformer_blocks.4.attn1.to_q.lora_A.weight"], None));
    let h3 = Tmp::new("h3.safetensors", &safetensors(&["diffusion_model.blocks.0.attn.qkv_proj.lora_A.weight"], None));
    let root = |t: &Tmp| vec![t.path().parent().unwrap().to_path_buf()];
    assert!(is_ltx_of(&root(&ltx), "ltx_move.safetensors"));
    assert!(!is_ltx_of(&root(&h3), "h3.safetensors"));
    assert!(!is_ltx_of(&root(&ltx), "missing.safetensors"));
    // IC-LoRA（要配參考影片才有用，檔頭有 reference_downscale_factor）：不算一般的影片 LoRA
    let ic = Tmp::new("ic.safetensors", &safetensors(&["diffusion_model.transformer_blocks.0.attn1.to_k.lora_A.weight"],
        Some(json!({"model_version": "2.3.0", "reference_downscale_factor": "2"}))));
    assert!(!is_ltx_of(&root(&ic), "ic.safetensors"));
    // H3：檔名沒寫 h3 也認得（LoRA、整顆模型）；LTX、找不到的檔不算
    assert!(is_h3_of(&root(&h3), "h3.safetensors"));
    let plain = Tmp::new("CinemaMix_v2.safetensors", &safetensors(&["blocks.0.attn.qkv_proj.weight", "video_patch_proj.weight", "audio_patch_proj.weight"], None));
    assert!(is_h3_of(&root(&plain), "CinemaMix_v2.safetensors"));
    assert!(!is_h3_of(&root(&ltx), "ltx_move.safetensors"));
    assert!(!is_h3_of(&root(&h3), "missing.safetensors"));
}

#[test]
fn detect_reads_headers_and_metadata() {
    let sdxl_lora = Tmp::new(
        "x.safetensors",
        &safetensors(
            &[
                "lora_unet_input_blocks_4_1_transformer_blocks_0_attn1_to_k.lora_down.weight",
                "lora_te2_text_model_encoder_layers_0_mlp_fc1.lora_up.weight",
            ],
            Some(
                json!({"ss_sd_model_name": "illustriousXL_v01.safetensors", "ss_base_model_version": "sdxl_base_v1-0"}),
            ),
        ),
    );
    assert_eq!(detect(sdxl_lora.path()), SDXL);
    assert_eq!(sublabel(sdxl_lora.path()), Some("Illustrious"));
    assert_eq!(detect(sdxl_lora.path()), SDXL); // 第二次走快取
                                                // 副檔名大小寫、.sft
    let flux = Tmp::new(
        "flux1-dev.SFT",
        &safetensors(
            &[
                "double_blocks.0.img_attn.qkv.weight",
                "single_blocks.0.linear1.weight",
            ],
            None,
        ),
    );
    assert_eq!(detect(flux.path()), FLUX);
    assert_eq!(sublabel(flux.path()), None);
    // 只有 metadata 看得出來
    let by_meta = Tmp::new(
        "l.safetensors",
        &safetensors(
            &["weird.key.lora_down.weight"],
            Some(json!({"modelspec.architecture": "stable-diffusion-v1"})),
        ),
    );
    assert_eq!(detect(by_meta.path()), SD15);
    // 舊家族
    let anima = Tmp::new(
        "a.safetensors",
        &safetensors(
            &["net.blocks.0.self_attn.q_proj.weight"],
            Some(json!({"ss_base_model_version": "sdxl_base_v1-0"})),
        ),
    );
    assert_eq!(detect(anima.path()), ANIMA);
    // 非模型副檔名
    let part = Tmp::new(
        "x.safetensors.part",
        &safetensors(&["double_blocks.0.img_attn.qkv.weight"], None),
    );
    assert_eq!(detect(part.path()), OTHER);
    assert_eq!(detect(Path::new("Z:\\no\\such\\file.safetensors")), OTHER);
}

#[test]
fn detect_survives_bad_headers() {
    // 檔頭長度宣稱 10GB（超過上限）
    let huge = Tmp::new(
        "huge.safetensors",
        &[&(10u64 << 30).to_le_bytes()[..], b"{}"].concat(),
    );
    assert_eq!(detect(huge.path()), OTHER);
    // 檔頭長度比整個檔案還大
    let lie = Tmp::new(
        "lie.safetensors",
        &[&1000u64.to_le_bytes()[..], b"{}"].concat(),
    );
    assert_eq!(detect(lie.path()), OTHER);
    // 不是 JSON、太短、空檔
    let junk = Tmp::new(
        "junk.safetensors",
        &[&4u64.to_le_bytes()[..], b"abcd"].concat(),
    );
    assert_eq!(detect(junk.path()), OTHER);
    assert_eq!(detect(Tmp::new("short.safetensors", b"abc").path()), OTHER);
    assert_eq!(detect(Tmp::new("empty.safetensors", b"").path()), OTHER);
}

fn gstr(out: &mut Vec<u8>, s: &str) {
    out.extend((s.len() as u64).to_le_bytes());
    out.extend(s.as_bytes());
}

/// 做一個最小的 GGUF v3：幾個 KV（含字串陣列、數字）＋ 張量資訊
fn gguf(arch: &str, tensors: &[&str]) -> Vec<u8> {
    let mut o = b"GGUF".to_vec();
    o.extend(3u32.to_le_bytes());
    o.extend((tensors.len() as u64).to_le_bytes());
    o.extend(3u64.to_le_bytes());
    gstr(&mut o, "general.architecture");
    o.extend(8u32.to_le_bytes());
    gstr(&mut o, arch);
    gstr(&mut o, "general.alignment");
    o.extend(4u32.to_le_bytes());
    o.extend(32u32.to_le_bytes());
    gstr(&mut o, "tokenizer.tokens");
    o.extend(9u32.to_le_bytes());
    o.extend(8u32.to_le_bytes());
    o.extend(2u64.to_le_bytes());
    gstr(&mut o, "a");
    gstr(&mut o, "bb");
    for t in tensors {
        gstr(&mut o, t);
        o.extend(2u32.to_le_bytes());
        o.extend(64u64.to_le_bytes());
        o.extend(64u64.to_le_bytes());
        o.extend(8u32.to_le_bytes());
        o.extend(0u64.to_le_bytes());
    }
    o
}

#[test]
fn gguf_image_signatures_and_import() {
    let anima = ["net.blocks.0.mlp.layer1.weight", "net.llm_adapter.blocks.0.cross_attn.q_proj.weight"];
    let bytes = gguf("cosmos", &anima);
    let renamed = Tmp::new("renamed-Q4.GGUF", &bytes);
    assert_eq!(detect(renamed.path()), ANIMA);
    assert_eq!(crate::model_dirs::classify_file(renamed.path()).0, Some("diffusion_models"));
    assert_eq!(detect(Tmp::new("anima.gguf", &gguf("cosmos", &anima[..1])).path()), OTHER);
    assert_eq!(detect(Tmp::new("qwen.gguf", &gguf("qwen3", &anima)).path()), OTHER);
    assert_eq!(detect(Tmp::new("bad.gguf", &bytes[..bytes.len()-1]).path()), OTHER);
    let qwen = gguf("qwen_image", &["txt_in.text_norm.weight","modulation.1.weight","transformer_blocks.0.attn.norm_q.weight",
        "img_in.weight","proj_out.weight","transformer_blocks.0.img_mlp.gate_up.weight"]);
    let file = Tmp::new("qwen-image.gguf", &qwen);
    let (kind, family, _) = crate::model_dirs::classify_file(file.path());
    assert_eq!((kind, family), (Some("diffusion_models"), QWEN21));
    let llm = Tmp::new("weights.gguf", &gguf("qwen3", &["blk.0.attn_q.weight"]));
    assert_eq!(crate::model_dirs::classify_file(llm.path()).0, Some("LLM"));
    assert_eq!(detect(Tmp::new("m.gguf", &gguf("moss_image", &["shared_block_modulation.weight","layers.0.proj.ffn_up_gate.weight"])).path()), MOSS);
    assert_eq!(detect(Tmp::new("k.gguf", &gguf("krea2", &["txtfusion.projector.weight"])).path()), KREA2);
    assert_eq!(detect(Tmp::new("h3.gguf", &gguf("minimax", &["video_patch_proj.weight","condition_proj.weight","audio_patch_proj.weight"])).path()), OTHER);
}

#[test]
fn gguf_detection() {
    let flux = Tmp::new(
        "flux1-dev-Q4_0.gguf",
        &gguf(
            "flux",
            &[
                "double_blocks.0.img_attn.qkv.weight",
                "single_blocks.0.linear1.weight",
            ],
        ),
    );
    assert_eq!(detect(flux.path()), FLUX);
    let sdxl = Tmp::new(
        "sdxl-Q8.gguf",
        &gguf(
            "sdxl",
            &[
                "label_emb.0.0.weight",
                "input_blocks.4.1.transformer_blocks.1.attn1.to_q.weight",
            ],
        ),
    );
    assert_eq!(detect(sdxl.path()), SDXL);
    // 張量名稱看不出來，靠 general.architecture
    let by_arch = Tmp::new("x.gguf", &gguf("sd3", &["some.tensor"]));
    assert_eq!(detect(by_arch.path()), SD3);
    // 只有通用注意力層不足以判別 Anima 或 Qwen-Image 2.1
    assert_eq!(
        detect(
            Tmp::new(
                "a.gguf",
                &gguf("anima", &["net.blocks.0.self_attn.q_proj.weight"])
            )
            .path()
        ),
        OTHER
    );
    assert_eq!(
        detect(
            Tmp::new(
                "q.gguf",
                &gguf("qwen_image", &["transformer_blocks.0.attn.to_q.weight"])
            )
            .path()
        ),
        OTHER
    );
    // 語言模型、壞檔、被截斷的檔
    assert_eq!(
        detect(Tmp::new("llm.gguf", &gguf("qwen3", &["blk.0.attn_q.weight"])).path()),
        OTHER
    );
    assert_eq!(
        detect(Tmp::new("bad.gguf", b"NOTGGUF-and-some-more-bytes").path()),
        OTHER
    );
    let full = gguf("flux", &["double_blocks.0.img_attn.qkv.weight"]);
    assert_eq!(
        detect(Tmp::new("cut.gguf", &full[..full.len() / 2]).path()),
        OTHER
    );
}

#[test]
fn display_names() {
    assert_eq!(label(SDXL), "SDXL（含 Pony、Illustrious、NoobAI）");
    assert_eq!(label(SD15), "SD 1.5");
    assert_eq!(label(OTHER), "其他");
    assert!(is_builtin(ANIMA) && is_builtin(QWEN21) && is_builtin(MOSS) && is_builtin(KREA2) && is_builtin(SDXL));
    assert!(!is_builtin(SD15) && !is_builtin(FLUX) && !is_builtin(OTHER));
    // 內建的維持在最前面（生成頁模型選單的順序）
    assert_eq!(
        FAMILY_NAMES
            .iter()
            .take(BUILTIN.len())
            .map(|(k, _)| *k)
            .collect::<Vec<_>>(),
        BUILTIN
    );
    let ids: std::collections::HashSet<_> = FAMILY_NAMES.iter().map(|(k, _)| *k).collect();
    assert_eq!(ids.len(), FAMILY_NAMES.len());
}

/// 手動：掃一個資料夾裡所有模型檔，對照舊規則與新規則（只讀檔頭）。
/// FAMILIES_SCAN_DIR=D:\AI\ComfyUI_models cargo test --lib families::tests::scan_real_files -- --ignored --nocapture
#[test]
#[ignore = "手動掃描真實模型資料夾，需要 FAMILIES_SCAN_DIR"]
fn scan_real_files() {
    fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
        let Ok(rd) = std::fs::read_dir(dir) else {
            return;
        };
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                walk(&p, out);
            } else if is_safetensors(&p) || is_gguf(&p) {
                out.push(p);
            }
        }
    }
    let root =
        PathBuf::from(std::env::var("FAMILIES_SCAN_DIR").expect("要設 FAMILIES_SCAN_DIR"));
    let mut files = vec![];
    walk(&root, &mut files);
    files.sort();
    let mut changed = 0;
    for p in &files {
        let rel = p.strip_prefix(&root).unwrap_or(p).display().to_string();
        let Ok(h) = read_header(p) else {
            println!("SCAN|{rel}|unreadable");
            continue;
        };
        let old = if is_gguf(p) {
            OTHER
        } else {
            legacy_classify(&h.keys)
        };
        let new = detect(p);
        let mark = if old != new {
            changed += 1;
            "CHANGED"
        } else {
            "same"
        };
        println!(
            "SCAN|{rel}|keys={}|old={old}|new={new}|sub={:?}|{mark}",
            h.keys.len(),
            sublabel(p)
        );
    }
    println!("SCAN|total={}|changed={changed}", files.len());
}

/// Wan 2.x、LTX-Video／LTX-2 的權重名稱跟 Anima（blocks.）、Qwen（transformer_blocks）撞名：要判成 other，不能被當成內建家族
#[test]
fn video_models_are_not_anima_or_qwen() {
    // Wan 2.1／2.2（ComfyUI model_detection.py：head.modulation、blocks.N.ffn.0、self_attn.q）
    let wan = s(&[
        "patch_embedding.weight",
        "text_embedding.0.weight",
        "time_embedding.0.weight",
        "time_projection.1.weight",
        "blocks.0.self_attn.q.weight",
        "blocks.0.self_attn.norm_q.weight",
        "blocks.0.cross_attn.k.weight",
        "blocks.0.ffn.0.weight",
        "blocks.0.ffn.2.weight",
        "blocks.0.modulation",
        "head.head.weight",
        "head.modulation",
    ]);
    assert_eq!(legacy_classify(&wan), ANIMA, "以前會被誤認成 Anima");
    assert_eq!(classify(&wan), OTHER);
    assert!(is_video_keys(&wan));
    // 帶前綴、image-to-video（cross_attn.k_img）
    assert_eq!(classify(&s(&["model.diffusion_model.blocks.3.cross_attn.k_img.weight", "model.diffusion_model.blocks.3.cross_attn.q.weight"])), OTHER);
    // Wan 的 LoRA（kohya／musubi／diffusers 命名）
    assert_eq!(classify(&s(&["diffusion_model.blocks.0.self_attn.q.lora_A.weight", "diffusion_model.blocks.0.self_attn.q.lora_B.weight"])), OTHER);
    assert_eq!(classify(&s(&["lora_unet_blocks_0_self_attn_q.lora_down.weight", "lora_unet_blocks_0_ffn_0.lora_up.weight"])), OTHER);
    // LTX-Video：transformer_blocks（舊規則會當成 Qwen）、adaln_single、scale_shift_table、patchify_proj
    let ltx = s(&[
        "model.diffusion_model.transformer_blocks.0.attn1.to_q.weight",
        "model.diffusion_model.transformer_blocks.0.attn2.to_k.weight",
        "model.diffusion_model.transformer_blocks.0.ff.net.0.proj.weight",
        "model.diffusion_model.transformer_blocks.0.scale_shift_table",
        "model.diffusion_model.adaln_single.linear.weight",
        "model.diffusion_model.patchify_proj.weight",
        "model.diffusion_model.caption_projection.linear_1.weight",
    ]);
    assert_eq!(legacy_classify(&ltx), QWEN21, "以前會被誤認成 Qwen");
    assert_eq!(classify(&ltx), OTHER);
    // LTX-2.3（10Eros）：只有 transformer_blocks.N.attn1＋audio 的名稱（真實檔頭 D:\AI\ComfyUI_models\checkpoints\10Eros_v1.5_DMD_INT8_checkpoint.safetensors）
    assert_eq!(
        classify(&s(&[
            "model.diffusion_model.transformer_blocks.0.attn1.to_k.weight_scale",
            "model.diffusion_model.transformer_blocks.0.audio_attn1.to_k.weight_scale",
            "model.diffusion_model.transformer_blocks.0.audio_to_video_attn.to_q.weight_scale",
            "model.diffusion_model.audio_adaln_single.linear.weight",
            "audio_vae.decoder.conv_in.conv.weight",
        ])),
        OTHER
    );
    // LTX 的 LoRA：只有 transformer_blocks.N.attn1／attn2、沒有 UNet 的結構
    assert_eq!(classify(&s(&["diffusion_model.transformer_blocks.4.attn1.to_q.lora_A.weight", "diffusion_model.transformer_blocks.4.ff.net.2.lora_B.weight"])), OTHER);
}

/// 影片 LoRA 下拉只列 LTX 的：LTX 認得出來，Wan、MiniMax H3、生圖家族都不算
#[test]
fn ltx_keys_only_for_ltx() {
    assert!(is_ltx_keys(&s(&["diffusion_model.transformer_blocks.4.attn1.to_q.lora_A.weight", "diffusion_model.transformer_blocks.4.audio_attn1.to_k.lora_B.weight"])));
    assert!(is_ltx_keys(&s(&["model.diffusion_model.adaln_single.linear.weight", "model.diffusion_model.transformer_blocks.0.attn1.to_k.weight"])));
    // Wan：self_attn.q、ffn.0
    assert!(!is_ltx_keys(&s(&["diffusion_model.blocks.0.self_attn.q.lora_A.weight", "diffusion_model.blocks.0.ffn.0.lora_B.weight"])));
    // MiniMax H3：blocks.N.attn.qkv_proj（真實檔頭 minimax_h3_fl2v_turbo_8step_v1.0_comfyui_bf16）
    assert!(!is_ltx_keys(&s(&["diffusion_model.blocks.0.attn.qkv_proj.lora_A.weight", "diffusion_model.blocks.0.attn.out_proj.lora_B.weight"])));
    // Qwen-Image：transformer_blocks.N.attn（不是 attn1）
    assert!(!is_ltx_keys(&s(&["transformer_blocks.0.attn.to_q.weight", "transformer_blocks.0.img_mlp.net.0.proj.weight"])));
    // SDXL 的 UNet 也有 attn1／attn2，但有 input_blocks
    assert!(!is_ltx_keys(&s(&["lora_unet_input_blocks_4_1_transformer_blocks_0_attn1_to_q.lora_down.weight", "lora_unet_label_emb_0_0.lora_down.weight"])));
}

/// MiniMax H3（影片）也用 blocks.N 開頭，不能被舊規則當成 Anima（酒館接口曾挑到 10Eros H3 去生圖而炸掉）
#[test]
fn minimax_h3_is_video_not_anima() {
    // 真實檔頭 10Eros_Max_h3_TURBO-hybrid_beta5_w4a8_14gb_optimized（整顆模型）
    assert_eq!(classify(&s(&["adaln_basis", "audio_patch_proj.weight", "blocks.0.adaln_proj.linear.weight", "blocks.0.attn.qkv_proj.weight",
        "blocks.0.attn.out_proj.weight", "blocks.0.mlp.fc1.weight", "token_refiner.blocks.0.attn.qkv_proj.weight", "video_patch_proj.weight"])), OTHER);
    // H3 LoRA（minimax_h3_fl2v_turbo_8step_v1.0_comfyui_bf16）
    assert_eq!(classify(&s(&["diffusion_model.blocks.0.attn.qkv_proj.lora_A.weight", "diffusion_model.blocks.0.attn.out_proj.lora_B.weight"])), OTHER);
    assert!(!is_ltx_keys(&s(&["blocks.0.attn.qkv_proj.weight", "video_patch_proj.weight"])));
    // H3 認得出來；Wan、LTX、Anima 不算
    assert!(is_h3_keys(&s(&["blocks.0.attn.qkv_proj.weight", "video_patch_proj.weight"])));
    assert!(is_h3_keys(&s(&["diffusion_model.blocks.0.attn.qkv_proj.lora_A.weight"])));
    assert!(!is_h3_keys(&s(&["diffusion_model.blocks.0.self_attn.q.lora_A.weight", "diffusion_model.blocks.0.ffn.0.lora_B.weight"])));
    assert!(!is_h3_keys(&s(&["diffusion_model.transformer_blocks.4.attn1.to_q.lora_A.weight"])));
    assert!(!is_h3_keys(&s(&["blocks.0.self_attn.q_proj.weight", "blocks.0.mlp.layer1.weight"])));
}

/// 影片模型的排除條件不能誤傷：Anima、Qwen、SDXL／SD1.5 的 UNet（也有 attn1／attn2）、SD3.5（transformer_blocks.N.attn2）照舊
#[test]
fn video_rules_leave_other_families_alone() {
    assert_eq!(classify(&s(&["net.blocks.0.self_attn.q_proj.weight", "net.blocks.0.adaln_modulation_self_attn.1.weight", "net.llm_adapter.blocks.0.cross_attn.q_proj.weight"])), ANIMA);
    assert_eq!(classify(&s(&["blocks.0.self_attn.q_proj.weight", "blocks.0.mlp.layer1.weight"])), ANIMA);
    assert_eq!(classify(&s(&["diffusion_model.net.blocks.12.cross_attn.k_proj.lora_A.weight"])), ANIMA);
    assert_eq!(classify(&s(&["transformer_blocks.0.attn.to_q.weight", "transformer_blocks.0.img_mlp.net.0.proj.weight", "transformer_blocks.0.attn.add_q_proj.weight"])), QWEN21);
    // SDXL／SD1.5：UNet 裡的 transformer_blocks.N.attn1
    assert_eq!(
        classify(&s(&["model.diffusion_model.input_blocks.4.1.transformer_blocks.1.attn1.to_q.weight", "model.diffusion_model.middle_block.1.transformer_blocks.9.attn2.to_k.weight"])),
        SDXL
    );
    assert_eq!(
        classify(&s(&["lora_unet_down_blocks_0_attentions_0_transformer_blocks_0_attn1_to_k.lora_down.weight", "lora_unet_down_blocks_3_resnets_0_conv1.lora_up.weight"])),
        SD15
    );
    // SD3.5：diffusers 命名的雙注意力區塊有 attn2、ff_context
    let sd35: Vec<String> = (0..24).flat_map(|i| [format!("transformer_blocks.{i}.attn2.to_q.weight"), format!("transformer_blocks.{i}.ff_context.net.0.proj.weight")]).collect();
    assert_eq!(classify(&sd35), SD3);
    assert!(!is_video_keys(&sd35));
    // CLIP Vision 之類也有 patch_embedding：不能算影片
    assert!(!is_video_keys(&s(&["vision_model.embeddings.patch_embedding.weight", "vision_model.encoder.layers.0.self_attn.q_proj.weight"])));
}

/// 真的影片模型檔頭（只讀檔頭）：ANIMA_TEST_VIDEO_FILE＝檔案路徑
/// cargo test --lib real_video_header -- --ignored --nocapture
#[test]
#[ignore]
fn real_video_header() {
    let Some(f) = std::env::var_os("ANIMA_TEST_VIDEO_FILE") else { return };
    let h = read_header(Path::new(&f)).expect("讀不到檔頭");
    println!("{} 個權重，家族＝{}，影片＝{}，H3＝{}，LTX＝{}", h.keys.len(), classify_with(&h.keys, Some(&h.meta)), is_video_keys(&h.keys), is_h3_keys(&h.keys), is_ltx_keys(&h.keys));
    assert_eq!(classify_with(&h.keys, Some(&h.meta)), OTHER);
}

#[test]
fn family_from_name_for_remote_nodes() {
    assert_eq!(family_from_name("anima-turbo-v1.1.safetensors"), ANIMA);
    assert_eq!(family_from_name("moss/moss_image_sft_int8_convrot.safetensors"), MOSS);
    assert_eq!(family_from_name("qwen_image_2.1_turbo_int8_convrot.safetensors"), QWEN21);
    assert_eq!(family_from_name("minimax_h3_image_bf16.safetensors"), MMIMG);
    assert_eq!(family_from_name("krea2_dev.safetensors"), KREA2);
    assert_eq!(family_from_name("illustriousXL_v20.safetensors"), SDXL);
    assert_eq!(family_from_name("flux1-dev.safetensors"), FLUX);
    assert_eq!(family_from_name("mystery_model.safetensors"), OTHER);
    assert_eq!(family_of_remote(&[], r"Anima\model-Q5.GGUF"), ANIMA);
    assert_eq!(family_of_remote(&[], "qwen-image-2.1-Q4.gguf"), QWEN21);
    for name in ["Animagine-XL.gguf", "animation.gguf", "qwen-image-2512.gguf", "anima/qwen3-4b.gguf", "anima/wan-video.gguf"] {
        assert_eq!(family_of_remote(&[], name), OTHER, "{name}");
    }
    let fake = Tmp::new("anima.gguf", &gguf("qwen3", &["blk.0.attn_q.weight"]));
    let local = fake.path();
    assert_eq!(family_of_remote(&[local.parent().unwrap().to_owned()], local.file_name().unwrap().to_str().unwrap()), OTHER);
    // 遠端 LoRA 可從資料夾名稱推測家族
    assert_eq!(lora_family_remote(&[], "moss\\char_a.safetensors", None), MOSS);
    assert_eq!(lora_family_remote(&[], "custom_style.safetensors", None), OTHER);
}
