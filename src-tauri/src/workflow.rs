use serde_json::{json, Map, Value};

use crate::config::GenerationConfig;

fn parse_object(text: &str) -> Result<Map<String, Value>, String> {
    let parsed: Value =
        serde_json::from_str(text).map_err(|error| format!("工作流 JSON 解析失败：{error}"))?;
    let Value::Object(mut root) = parsed else {
        return Err("工作流 JSON 顶层必须是对象。".to_string());
    };
    if !root.contains_key("class_type") {
        if let Some(Value::Object(prompt)) = root.get("prompt") {
            root = prompt.clone();
        }
    }
    if root.is_empty() {
        return Err("工作流 JSON 不能为空对象。".to_string());
    }
    Ok(root)
}

fn text_node_mut<'a>(
    root: &'a mut Map<String, Value>,
    positive_node_id: &str,
) -> Result<&'a mut Map<String, Value>, String> {
    let node = root
        .get_mut(positive_node_id)
        .ok_or_else(|| format!("工作流中找不到正向节点 {positive_node_id}。"))?;
    let node = node
        .as_object_mut()
        .ok_or_else(|| format!("正向节点 {positive_node_id} 不是对象。"))?;
    if !node.contains_key("class_type") {
        return Err(format!("正向节点 {positive_node_id} 缺少 class_type。"));
    }
    Ok(node)
}

pub fn validate_imported_workflow(
    text: &str,
    positive_node_id: &str,
) -> Result<(), String> {
    let mut root = parse_object(text)?;
    let sampler_count = root
        .values()
        .filter(|node| {
            node.get("class_type")
                .and_then(Value::as_str)
                .is_some_and(|class_type| class_type.contains("KSampler"))
        })
        .count();
    if sampler_count == 0 {
        return Err("导入的工作流中没有 KSampler 节点。".to_string());
    }

    let node = text_node_mut(&mut root, positive_node_id)?;
    let inputs = node
        .get("inputs")
        .and_then(Value::as_object)
        .ok_or_else(|| format!("正向节点 {positive_node_id} 缺少 inputs。"))?;
    if !inputs.contains_key("text")
        && !inputs.contains_key("text_g")
        && !inputs.contains_key("text_l")
    {
        return Err(format!(
            "正向节点 {positive_node_id} 没有 text/text_g/text_l 输入，无法写入提示词。"
        ));
    }
    Ok(())
}

fn set_text_inputs(node: &mut Map<String, Value>, prompt: &str) -> Result<(), String> {
    let inputs = node
        .entry("inputs")
        .or_insert_with(|| Value::Object(Map::new()))
        .as_object_mut()
        .ok_or_else(|| "正向节点的 inputs 不是对象。".to_string())?;
    let mut wrote = false;
    for key in ["text", "text_g", "text_l"] {
        if inputs.contains_key(key) {
            inputs.insert(key.to_string(), Value::String(prompt.to_string()));
            wrote = true;
        }
    }
    if wrote {
        Ok(())
    } else {
        Err("正向节点没有 text/text_g/text_l 输入，无法写入提示词。".to_string())
    }
}

/// 内置标准节点 SDXL 文生图：不依赖任何自定义节点。
pub fn builtin_workflow(
    config: &GenerationConfig,
    model: &str,
    prompt: &str,
    seed: u32,
) -> Value {
    json!({
        "3": {
            "class_type": "CheckpointLoaderSimple",
            "inputs": { "ckpt_name": model }
        },
        "4": {
            "class_type": "CLIPTextEncode",
            "inputs": { "text": prompt, "clip": ["3", 1] }
        },
        "5": {
            "class_type": "CLIPTextEncode",
            "inputs": { "text": config.negative_prompt, "clip": ["3", 1] }
        },
        "6": {
            "class_type": "EmptyLatentImage",
            "inputs": {
                "width": config.width,
                "height": config.height,
                "batch_size": 1
            }
        },
        "7": {
            "class_type": "KSampler",
            "inputs": {
                "seed": seed,
                "steps": config.steps,
                "cfg": config.cfg,
                "sampler_name": config.sampler_name,
                "scheduler": config.scheduler,
                "denoise": 1.0,
                "model": ["3", 0],
                "positive": ["4", 0],
                "negative": ["5", 0],
                "latent_image": ["6", 0]
            }
        },
        "8": {
            "class_type": "VAEDecode",
            "inputs": { "samples": ["7", 0], "vae": ["3", 2] }
        },
        "9": {
            "class_type": "SaveImage",
            "inputs": { "filename_prefix": "ComfyBridge", "images": ["8", 0] }
        }
    })
}

fn apply_common_patches(
    root: &mut Map<String, Value>,
    config: &GenerationConfig,
    model: &str,
    seed: u32,
) {
    for node in root.values_mut() {
        let Some(node) = node.as_object_mut() else {
            continue;
        };
        let Some(class_type) = node
            .get("class_type")
            .and_then(Value::as_str)
            .map(str::to_string)
        else {
            continue;
        };
        let Some(inputs) = node.get_mut("inputs").and_then(Value::as_object_mut) else {
            continue;
        };
        match class_type.as_str() {
            "CheckpointLoaderSimple" => {
                inputs.insert("ckpt_name".to_string(), Value::String(model.to_string()));
            }
            "EmptyLatentImage" => {
                inputs.insert("width".to_string(), json!(config.width));
                inputs.insert("height".to_string(), json!(config.height));
                inputs.insert("batch_size".to_string(), json!(1));
            }
            "KSampler" => {
                inputs.insert("seed".to_string(), json!(seed));
                inputs.insert("steps".to_string(), json!(config.steps));
                inputs.insert("cfg".to_string(), json!(config.cfg));
                inputs.insert(
                    "sampler_name".to_string(),
                    Value::String(config.sampler_name.clone()),
                );
                inputs.insert(
                    "scheduler".to_string(),
                    Value::String(config.scheduler.clone()),
                );
            }
            "KSamplerAdvanced" => {
                inputs.insert("noise_seed".to_string(), json!(seed));
                inputs.insert("steps".to_string(), json!(config.steps));
                inputs.insert("cfg".to_string(), json!(config.cfg));
                inputs.insert(
                    "sampler_name".to_string(),
                    Value::String(config.sampler_name.clone()),
                );
                inputs.insert(
                    "scheduler".to_string(),
                    Value::String(config.scheduler.clone()),
                );
            }
            _ => {}
        }
    }
}

/// 自定义 API JSON：必须显式指定正向节点；标准节点参数尽力覆写。
pub fn imported_workflow(
    config: &GenerationConfig,
    model: &str,
    prompt: &str,
    seed: u32,
) -> Result<Value, String> {
    validate_imported_workflow(&config.workflow_json, &config.positive_node_id)?;
    let mut root = parse_object(&config.workflow_json)?;
    {
        let node = text_node_mut(&mut root, &config.positive_node_id)?;
        set_text_inputs(node, prompt)?;
    }
    apply_common_patches(&mut root, config, model, seed);
    Ok(Value::Object(root))
}

pub fn build_workflow(
    config: &GenerationConfig,
    model: &str,
    prompt: &str,
    seed: u32,
) -> Result<Value, String> {
    if config.workflow_json.trim().is_empty() {
        if config.positive_node_id != "4" {
            return Err("内置工作流的正向节点固定为 4；请恢复默认或导入 API JSON。".to_string());
        }
        Ok(builtin_workflow(config, model, prompt, seed))
    } else {
        imported_workflow(config, model, prompt, seed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn generation() -> GenerationConfig {
        GenerationConfig::default()
    }

    const MODEL: &str = "RealVisXL_V4.0.safetensors";

    #[test]
    fn builtin_uses_recommended_sdxl_defaults() {
        let config = generation();
        let workflow = build_workflow(&config, MODEL, "一只在窗边看书的猫", 12345).unwrap();
        assert_eq!(workflow["3"]["inputs"]["ckpt_name"], MODEL);
        assert_eq!(workflow["4"]["inputs"]["text"], "一只在窗边看书的猫");
        assert_eq!(workflow["7"]["inputs"]["seed"], 12345);
        assert_eq!(workflow["7"]["inputs"]["sampler_name"], "dpmpp_2m");
        assert_eq!(workflow["7"]["inputs"]["scheduler"], "karras");
        assert_eq!(workflow["7"]["inputs"]["steps"], 24);
        assert_eq!(workflow["7"]["inputs"]["cfg"], 4.5);
        assert_eq!(workflow["9"]["class_type"], "SaveImage");
    }

    #[test]
    fn imported_workflow_is_patched_without_custom_nodes() {
        let workflow = json!({
            "10": {
                "class_type": "CheckpointLoaderSimple",
                "inputs": {"ckpt_name": "old.safetensors"}
            },
            "11": {
                "class_type": "CLIPTextEncode",
                "inputs": {"text": "old prompt", "clip": ["10", 1]}
            },
            "12": {
                "class_type": "EmptyLatentImage",
                "inputs": {"width": 512, "height": 512, "batch_size": 2}
            },
            "13": {
                "class_type": "KSampler",
                "inputs": {
                    "seed": 1, "steps": 8, "cfg": 1.0,
                    "sampler_name": "euler", "scheduler": "normal",
                    "positive": ["11", 0]
                }
            },
            "14": {
                "class_type": "SaveImage",
                "inputs": {"filename_prefix": "X", "images": ["13", 0]}
            }
        });
        let mut config = generation();
        config.workflow_json = serde_json::to_string(&workflow).unwrap();
        config.positive_node_id = "11".to_string();
        config.width = 1024;
        config.height = 1024;
        let patched = build_workflow(&config, MODEL, "new prompt", 99).unwrap();
        assert_eq!(patched["11"]["inputs"]["text"], "new prompt");
        assert_eq!(patched["10"]["inputs"]["ckpt_name"], MODEL);
        assert_eq!(patched["12"]["inputs"]["batch_size"], 1);
        assert_eq!(patched["13"]["inputs"]["seed"], 99);
    }

    #[test]
    fn imported_workflow_uses_model_from_comfy_config() {
        let mut config = generation();
        config.workflow_json = json!({
            "1": {
                "class_type": "CheckpointLoaderSimple",
                "inputs": {"ckpt_name": "old.safetensors"}
            },
            "2": {
                "class_type": "CLIPTextEncode",
                "inputs": {"text": "old", "clip": ["1", 1]}
            },
            "3": {
                "class_type": "KSampler",
                "inputs": {"positive": ["2", 0]}
            }
        })
        .to_string();
        config.positive_node_id = "2".to_string();
        let patched = build_workflow(
            &config,
            "animagine-xl-4.0-opt.safetensors",
            "new prompt",
            1,
        )
        .unwrap();
        assert_eq!(
            patched["1"]["inputs"]["ckpt_name"],
            "animagine-xl-4.0-opt.safetensors"
        );
    }

    #[test]
    fn legacy_workflows_do_not_gain_preset_quality_words() {
        let mut config = generation();
        config.workflow_json = json!({
            "1": {
                "class_type": "CheckpointLoaderSimple",
                "inputs": {"ckpt_name": "old.safetensors"}
            },
            "2": {
                "class_type": "CLIPTextEncode",
                "inputs": {"text": "old", "clip": ["1", 1]}
            },
            "3": {
                "class_type": "KSampler",
                "inputs": {"positive": ["2", 0]}
            }
        })
        .to_string();
        config.positive_node_id = "2".to_string();
        let patched = build_workflow(&config, MODEL, "用户原文", 1).unwrap();
        assert_eq!(patched["2"]["inputs"]["text"], "用户原文");
        let serialized = serde_json::to_string(&patched).unwrap();
        assert!(!serialized.contains("masterpiece"));
        assert!(!serialized.contains("best quality"));

        let builtin = build_workflow(
            &generation(),
            MODEL,
            "另一段用户原文",
            2,
        )
        .unwrap();
        assert_eq!(builtin["4"]["inputs"]["text"], "另一段用户原文");
        assert_eq!(builtin["5"]["inputs"]["text"], generation().negative_prompt);
    }

    #[test]
    fn missing_positive_node_is_rejected() {
        let mut config = generation();
        config.workflow_json = json!({
            "1": {"class_type": "KSampler", "inputs": {}}
        })
        .to_string();
        config.positive_node_id = "99".to_string();
        assert!(build_workflow(&config, MODEL, "x", 1).is_err());
    }

    #[test]
    fn builtin_positive_node_must_be_four() {
        let mut config = generation();
        config.positive_node_id = "5".to_string();
        assert!(build_workflow(&config, MODEL, "x", 1).is_err());
    }
}
