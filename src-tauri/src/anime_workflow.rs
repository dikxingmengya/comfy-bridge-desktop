//! Animagine / RealVisXL 的文生图 preset 工作流。
//!
//! 本模块只构造本机 ComfyUI 的 API prompt，不读取、不修改用户已有的 UI 工作流。
//! checkpoint 与手部检测模型都来自编译期白名单，调用方只能选择
//! [`Model`] / [`Profile`] 与真实提示词，不能注入任意模型路径、图片或远端地址。

use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};

pub const CHECKPOINT_ANIMAGINE_V4: &str = "animagine-xl-4.0-opt.safetensors";
pub const CHECKPOINT_ANIMAGINE_V31: &str = "animagine-xl-3.1.safetensors";
pub const CHECKPOINT_REALVISXL: &str = "RealVisXL_V4.0.safetensors";

const HAND_DETECTOR_MODEL: &str = "bbox/hand_yolov8s.pt";

const BASE_SIZE: u32 = 1024;
/// 服务端可以指定的尺寸硬边界；超过就拒绝任务，而不是悄悄改小。
pub const MIN_SIZE: u32 = 128;
pub const MAX_SIZE: u32 = 4096;
/// 单边 64 对齐：SDXL 在 64 的倍数上最稳，也和插件侧的预设/上限规则一致。
pub const SIZE_STEP: u32 = 64;
/// 高清二采的单边上限：736×1856 已经接近 12G 显存上限，再大容易 OOM。
pub const HIRES_MAX_SIZE: u32 = 3072;
const HIRES_STEPS: u32 = 16;
/// 第二段高清重绘的降噪：保留 1024 基图构图，只补细节。
const HIRES_DENOISE: f64 = 0.42;
/// 修手步数：比基图少，避免在局部反复过采样。
const HAND_REFINE_STEPS: u32 = 14;
/// 修手降噪：适中，既能修正手指，又不把检测框内的构图全部换掉。
const HAND_REFINE_DENOISE: f64 = 0.45;
const HAND_GUIDE_SIZE: f64 = 512.0;
const HAND_MAX_SIZE: f64 = 1024.0;
const HAND_BBOX_THRESHOLD: f64 = 0.4;
const HAND_BBOX_DILATION: u32 = 10;
const HAND_BBOX_CROP_FACTOR: f64 = 3.0;

/// 跨采样段错开种子；同一用户种子在基图、高清重绘、修手之间不重复。
const SEED_SEGMENT_STRIDE: u64 = 0x9E37_79B9_7F4A_7C15;
const SEED_HIRES_SEGMENT: u64 = 1;
const SEED_HANDS_SEGMENT: u64 = 2;

// 每个模型独立的正向内置词只描述质量/画风，不包含人物、服装、场景等主题；
// 这样 `system_prompt` 默认开启时也不会把用户主题绑死。
const SYSTEM_ANIMAGINE_V4_POSITIVE: &str =
    "masterpiece, best quality, high score, great score, absurdres, very aesthetic";
const SYSTEM_ANIMAGINE_V4_NEGATIVE: &str =
    "lowres, bad anatomy, bad hands, text, error, missing fingers, extra digits, fewer digits, \
     cropped, worst quality, low quality, low score, bad score, average score, signature, \
     watermark, username, blurry";
const SYSTEM_ANIMAGINE_V31_POSITIVE: &str =
    "masterpiece, best quality, high score, great score, absurdres";
const SYSTEM_ANIMAGINE_V31_NEGATIVE: &str =
    "lowres, bad anatomy, bad hands, text, error, missing fingers, extra digits, fewer digits, \
     cropped, worst quality, low quality, low score, bad score, average score, signature, \
     watermark, username, blurry, jpeg artifacts";
const SYSTEM_REALVISXL_POSITIVE: &str =
    "RAW photo, photorealistic, realistic, high detail, detailed skin texture, natural lighting, \
     85mm lens, sharp focus, film grain";
const SYSTEM_REALVISXL_NEGATIVE: &str =
    "cgi, 3d render, illustration, painting, anime, cartoon, sketch, lowres, blurry, \
     bad anatomy, bad hands, extra fingers, watermark, text, signature, deformed, jpeg artifacts";

/// 协议中的模型枚举。checkpoint 名由这个枚举固定映射，不能由请求方提供。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Model {
    #[serde(rename = "animagine_v4")]
    AnimagineV4,
    #[serde(rename = "animagine_v31")]
    AnimagineV31,
    #[serde(rename = "realvisxl")]
    RealVisXl,
}

impl Default for Model {
    fn default() -> Self {
        Self::AnimagineV4
    }
}

impl Model {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::AnimagineV4 => "animagine_v4",
            Self::AnimagineV31 => "animagine_v31",
            Self::RealVisXl => "realvisxl",
        }
    }

    pub const fn checkpoint(self) -> &'static str {
        match self {
            Self::AnimagineV4 => CHECKPOINT_ANIMAGINE_V4,
            Self::AnimagineV31 => CHECKPOINT_ANIMAGINE_V31,
            Self::RealVisXl => CHECKPOINT_REALVISXL,
        }
    }

    fn style(self) -> ModelStyle {
        match self {
            Self::AnimagineV4 => ModelStyle {
                checkpoint: self.checkpoint(),
                positive: SYSTEM_ANIMAGINE_V4_POSITIVE,
                negative: SYSTEM_ANIMAGINE_V4_NEGATIVE,
                base_steps: 24,
                base_cfg: 5.5,
                sampler_name: "euler_ancestral",
                scheduler: "normal",
                hand_cfg: 5.5,
            },
            Self::AnimagineV31 => ModelStyle {
                checkpoint: self.checkpoint(),
                positive: SYSTEM_ANIMAGINE_V31_POSITIVE,
                negative: SYSTEM_ANIMAGINE_V31_NEGATIVE,
                base_steps: 26,
                base_cfg: 5.5,
                sampler_name: "euler_ancestral",
                scheduler: "normal",
                hand_cfg: 5.5,
            },
            Self::RealVisXl => ModelStyle {
                checkpoint: self.checkpoint(),
                positive: SYSTEM_REALVISXL_POSITIVE,
                negative: SYSTEM_REALVISXL_NEGATIVE,
                base_steps: 28,
                base_cfg: 4.5,
                sampler_name: "dpmpp_2m",
                scheduler: "karras",
                hand_cfg: 4.5,
            },
        }
    }
}

/// 协议中的出图档位。RealVisXL 只保留旧的 `fast` 入口。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Profile {
    #[serde(rename = "fast")]
    Fast,
    #[serde(rename = "fast_hands")]
    FastHands,
    #[serde(rename = "hd_hands")]
    HdHands,
}

impl Default for Profile {
    fn default() -> Self {
        Self::FastHands
    }
}

impl Profile {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Fast => "fast",
            Self::FastHands => "fast_hands",
            Self::HdHands => "hd_hands",
        }
    }
}

/// 手部检测模型的固定枚举。当前机器只安装了 bbox/hand_yolov8s.pt。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HandDetector {
    UltralyticsHandYolov8s,
}

impl HandDetector {
    const fn model_name(self) -> &'static str {
        match self {
            Self::UltralyticsHandYolov8s => HAND_DETECTOR_MODEL,
        }
    }
}

const HAND_DETECTOR: HandDetector = HandDetector::UltralyticsHandYolov8s;

#[derive(Debug, Clone, Copy)]
struct ModelStyle {
    checkpoint: &'static str,
    positive: &'static str,
    negative: &'static str,
    base_steps: u32,
    base_cfg: f64,
    sampler_name: &'static str,
    scheduler: &'static str,
    hand_cfg: f64,
}

/// 桥接协议里的 generation 字段。
///
/// 所有字段都有默认值，便于旧客户端只传想覆盖的部分；未知字段会被忽略。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PresetRequest {
    #[serde(default)]
    pub model: Model,
    #[serde(default)]
    pub profile: Profile,
    #[serde(default)]
    pub negative: String,
    #[serde(default = "default_system_prompt")]
    pub system_prompt: bool,
    #[serde(default)]
    pub visible_text: bool,
    #[serde(default)]
    pub seed: Option<u32>,
    /// 基础出图宽高（服务端 sizes_v1）。成对出现；缺省时用工作器默认 1024²。
    #[serde(default)]
    pub width: Option<u32>,
    #[serde(default)]
    pub height: Option<u32>,
}

impl Default for PresetRequest {
    fn default() -> Self {
        Self {
            model: Model::default(),
            profile: Profile::default(),
            negative: String::new(),
            system_prompt: true,
            visible_text: false,
            seed: None,
            width: None,
            height: None,
        }
    }
}

impl PresetRequest {
    /// 解析基础出图尺寸；成对、64 对齐、在 [MIN_SIZE, MAX_SIZE] 内才算合法。
    ///
    /// 只给一半、不是 64 的倍数或越界时返回错误，让任务失败并回传明确原因，
    /// 而不是静默换成别的尺寸画出一张“看起来没问题但尺寸不对”的图。
    pub fn base_size(&self) -> Result<(u32, u32), String> {
        match (self.width, self.height) {
            (None, None) => Ok((BASE_SIZE, BASE_SIZE)),
            (Some(width), Some(height)) => {
                for (label, value) in [("宽", width), ("高", height)] {
                    if !(MIN_SIZE..=MAX_SIZE).contains(&value) {
                        return Err(format!(
                            "请求的{label}度 {value} 超出工作器支持的 {MIN_SIZE}..{MAX_SIZE}"
                        ));
                    }
                    if value % SIZE_STEP != 0 {
                        return Err(format!(
                            "请求的{label}度 {value} 不是 {SIZE_STEP} 的倍数"
                        ));
                    }
                }
                Ok((width, height))
            }
            _ => Err("请求的尺寸缺少宽或高；宽高必须成对出现".to_string()),
        }
    }

    /// hd-hands 的高清二采目标：保持长宽比约 1.5×，按 64 就近取整并封顶。
    pub fn hires_size(&self) -> Result<(u32, u32), String> {
        let (width, height) = self.base_size()?;
        Ok((hires_side(width), hires_side(height)))
    }
}

/// 1.5 倍后按 64 就近（.5 向上）取整，并夹在 [SIZE_STEP, HIRES_MAX_SIZE] 内。
fn hires_side(base: u32) -> u32 {
    let scaled = (u64::from(base) * 3 + 1) / 2;
    let rounded = (scaled + u64::from(SIZE_STEP) / 2) / u64::from(SIZE_STEP)
        * u64::from(SIZE_STEP);
    rounded.clamp(
        u64::from(SIZE_STEP),
        u64::from(HIRES_MAX_SIZE),
    ) as u32
}

impl PresetRequest {
    /// Actual built-in CLIP prefixes, also reported to the prompt owner.
    pub fn system_tags(&self) -> (&'static str, String) {
        if !self.system_prompt {
            return ("", String::new());
        }
        let style = self.model.style();
        let negative = if self.visible_text {
            style.negative.split(", ").filter(|tag| *tag != "text").collect::<Vec<_>>().join(", ")
        } else {
            style.negative.to_owned()
        };
        (style.positive, negative)
    }
}

fn default_system_prompt() -> bool {
    true
}

fn normalize_prompt_part(text: &str) -> &str {
    text.trim().trim_matches(',').trim()
}

/// 系统质量词在前，用户真实提示词原样叠加在后。
///
/// 空用户提示词是合法的（负面-only 场景）；此时只返回系统质量词。
fn compose_prompt(system: &str, user: &str) -> String {
    let system = normalize_prompt_part(system);
    let user = normalize_prompt_part(user);
    match (system.is_empty(), user.is_empty()) {
        (true, true) => String::new(),
        (true, false) => user.to_string(),
        (false, true) => system.to_string(),
        (false, false) => format!("{system}, {user}"),
    }
}

fn segment_seed(seed: u64, segment: u64) -> u64 {
    seed.wrapping_add(SEED_SEGMENT_STRIDE.wrapping_mul(segment))
}

fn save_prefix(model: Model, profile: Profile) -> String {
    format!("ComfyBridge_{}_{}", model.as_str(), profile.as_str())
}

fn insert_node(
    graph: &mut Map<String, Value>,
    id: &str,
    class_type: &str,
    inputs: Value,
) -> Result<(), String> {
    let Value::Object(inputs) = inputs else {
        return Err(format!("节点 {id} 的 inputs 必须是对象。"));
    };
    if graph.contains_key(id) {
        return Err(format!("工作流节点 ID 重复：{id}。"));
    }
    let mut node = Map::new();
    node.insert(
        "class_type".to_string(),
        Value::String(class_type.to_string()),
    );
    node.insert("inputs".to_string(), Value::Object(inputs));
    graph.insert(id.to_string(), Value::Object(node));
    Ok(())
}

fn insert_base_nodes(
    graph: &mut Map<String, Value>,
    style: &ModelStyle,
    positive: &str,
    negative: &str,
    seed: u64,
    width: u32,
    height: u32,
) -> Result<(), String> {
    insert_node(
        graph,
        "1",
        "CheckpointLoaderSimple",
        json!({ "ckpt_name": style.checkpoint }),
    )?;
    insert_node(
        graph,
        "2",
        "CLIPTextEncode",
        json!({ "text": positive, "clip": ["1", 1] }),
    )?;
    insert_node(
        graph,
        "3",
        "CLIPTextEncode",
        json!({ "text": negative, "clip": ["1", 1] }),
    )?;
    insert_node(
        graph,
        "4",
        "EmptyLatentImage",
        json!({ "width": width, "height": height, "batch_size": 1 }),
    )?;
    insert_node(
        graph,
        "5",
        "KSampler",
        json!({
            "seed": seed,
            "steps": style.base_steps,
            "cfg": style.base_cfg,
            "sampler_name": style.sampler_name,
            "scheduler": style.scheduler,
            "denoise": 1.0,
            "model": ["1", 0],
            "positive": ["2", 0],
            "negative": ["3", 0],
            "latent_image": ["4", 0],
        }),
    )?;
    Ok(())
}

fn insert_hand_refiner(
    graph: &mut Map<String, Value>,
    style: &ModelStyle,
    detector_id: &str,
    detailer_id: &str,
    image_id: &str,
    image_slot: u64,
    seed: u64,
) -> Result<(), String> {
    insert_node(
        graph,
        detector_id,
        "UltralyticsDetectorProvider",
        json!({ "model_name": HAND_DETECTOR.model_name() }),
    )?;
    insert_node(
        graph,
        detailer_id,
        "FaceDetailer",
        json!({
            "image": [image_id, image_slot],
            "model": ["1", 0],
            "clip": ["1", 1],
            "vae": ["1", 2],
            "guide_size": HAND_GUIDE_SIZE,
            "guide_size_for": true,
            "max_size": HAND_MAX_SIZE,
            "seed": seed,
            "steps": HAND_REFINE_STEPS,
            "cfg": style.hand_cfg,
            "sampler_name": style.sampler_name,
            "scheduler": style.scheduler,
            "positive": ["2", 0],
            "negative": ["3", 0],
            "denoise": HAND_REFINE_DENOISE,
            "feather": 5,
            "noise_mask": true,
            "force_inpaint": true,
            "bbox_threshold": HAND_BBOX_THRESHOLD,
            "bbox_dilation": HAND_BBOX_DILATION,
            "bbox_crop_factor": HAND_BBOX_CROP_FACTOR,
            "sam_detection_hint": "center-1",
            "sam_dilation": 0,
            "sam_threshold": 0.93,
            "sam_bbox_expansion": 0,
            "sam_mask_hint_threshold": 0.7,
            "sam_mask_hint_use_negative": "False",
            "drop_size": 10,
            "bbox_detector": [detector_id, 0],
            "wildcard": "",
            "cycle": 1,
        }),
    )?;
    Ok(())
}

/// 构造 ComfyUI `/prompt` 可直接使用的 API 图。
///
/// - `positive` 是桥接任务里的真实用户正向提示词；系统质量词在前、用户在后。
/// - `negative` 来自 [`PresetRequest::negative`]。
/// - `system_prompt == false` 时完全只使用用户正向/负向字符串，因此正向为空、
///   仅负向有内容的请求也能构造成功。
/// - `seed` 用于基图；高清重绘与修手使用不同但确定性的派生种子。
pub fn build_preset(
    request: &PresetRequest,
    positive: &str,
    seed: u64,
) -> Result<Value, String> {
    if request.model == Model::RealVisXl && request.profile != Profile::Fast {
        return Err(
            "RealVisXL 只保留 fast 档；修手/高清请使用 animagine_v4 或 animagine_v31。"
                .to_string(),
        );
    }

    let style = request.model.style();
    // 开启系统词：按模型的正面预设在前，用户正面词原样叠加；负面预设同样
    // 与用户负面词叠加。关闭系统词：正向/负向都只使用请求里的原文，不做
    // 去逗号等改写，避免改变用户自己的提示词。
    let (positive_text, negative_text) = if request.system_prompt {
        let (prefix, negative) = request.system_tags();
        (
            compose_prompt(prefix, positive),
            compose_prompt(&negative, &request.negative),
        )
    } else {
        (positive.to_string(), request.negative.clone())
    };

    let hands_seed = segment_seed(seed, SEED_HANDS_SEGMENT);
    let prefix = save_prefix(request.model, request.profile);
    let (width, height) = request.base_size()?;
    let mut graph = Map::new();
    insert_base_nodes(
        &mut graph,
        &style,
        &positive_text,
        &negative_text,
        seed,
        width,
        height,
    )?;

    match request.profile {
        Profile::Fast => {
            insert_node(
                &mut graph,
                "6",
                "VAEDecode",
                json!({ "samples": ["5", 0], "vae": ["1", 2] }),
            )?;
            insert_node(
                &mut graph,
                "7",
                "SaveImage",
                json!({ "filename_prefix": prefix, "images": ["6", 0] }),
            )?;
        }
        Profile::FastHands => {
            insert_node(
                &mut graph,
                "6",
                "VAEDecode",
                json!({ "samples": ["5", 0], "vae": ["1", 2] }),
            )?;
            insert_hand_refiner(&mut graph, &style, "7", "8", "6", 0, hands_seed)?;
            insert_node(
                &mut graph,
                "9",
                "SaveImage",
                json!({ "filename_prefix": prefix, "images": ["8", 0] }),
            )?;
        }
        Profile::HdHands => {
            let (hires_width, hires_height) = request.hires_size()?;
            insert_node(
                &mut graph,
                "6",
                "LatentUpscale",
                json!({
                    "samples": ["5", 0],
                    "upscale_method": "nearest-exact",
                    "width": hires_width,
                    "height": hires_height,
                    "crop": "disabled",
                }),
            )?;
            insert_node(
                &mut graph,
                "7",
                "KSampler",
                json!({
                    "seed": segment_seed(seed, SEED_HIRES_SEGMENT),
                    "steps": HIRES_STEPS,
                    "cfg": style.base_cfg,
                    "sampler_name": style.sampler_name,
                    "scheduler": style.scheduler,
                    "denoise": HIRES_DENOISE,
                    "model": ["1", 0],
                    "positive": ["2", 0],
                    "negative": ["3", 0],
                    "latent_image": ["6", 0],
                }),
            )?;
            insert_node(
                &mut graph,
                "8",
                "VAEDecode",
                json!({ "samples": ["7", 0], "vae": ["1", 2] }),
            )?;
            insert_hand_refiner(&mut graph, &style, "9", "10", "8", 0, hands_seed)?;
            insert_node(
                &mut graph,
                "11",
                "SaveImage",
                json!({ "filename_prefix": prefix, "images": ["10", 0] }),
            )?;
        }
    }

    let workflow = Value::Object(graph);
    validate_graph(&workflow)?;
    Ok(workflow)
}

fn required_inputs(class_type: &str) -> Option<&'static [&'static str]> {
    match class_type {
        "CheckpointLoaderSimple" => Some(&["ckpt_name"]),
        "CLIPTextEncode" => Some(&["text", "clip"]),
        "EmptyLatentImage" => Some(&["width", "height", "batch_size"]),
        "KSampler" => Some(&[
            "seed",
            "steps",
            "cfg",
            "sampler_name",
            "scheduler",
            "denoise",
            "model",
            "positive",
            "negative",
            "latent_image",
        ]),
        "LatentUpscale" => Some(&[
            "samples",
            "upscale_method",
            "width",
            "height",
            "crop",
        ]),
        "VAEDecode" => Some(&["samples", "vae"]),
        "UltralyticsDetectorProvider" => Some(&["model_name"]),
        "FaceDetailer" => Some(&[
            "image",
            "model",
            "clip",
            "vae",
            "guide_size",
            "guide_size_for",
            "max_size",
            "seed",
            "steps",
            "cfg",
            "sampler_name",
            "scheduler",
            "positive",
            "negative",
            "denoise",
            "feather",
            "noise_mask",
            "force_inpaint",
            "bbox_threshold",
            "bbox_dilation",
            "bbox_crop_factor",
            "sam_detection_hint",
            "sam_dilation",
            "sam_threshold",
            "sam_bbox_expansion",
            "sam_mask_hint_threshold",
            "sam_mask_hint_use_negative",
            "drop_size",
            "bbox_detector",
            "wildcard",
            "cycle",
        ]),
        "SaveImage" => Some(&["filename_prefix", "images"]),
        _ => None,
    }
}

fn output_count(class_type: &str) -> Option<usize> {
    match class_type {
        "CheckpointLoaderSimple" => Some(3),
        "CLIPTextEncode" => Some(1),
        "EmptyLatentImage" => Some(1),
        "KSampler" => Some(1),
        "LatentUpscale" => Some(1),
        "VAEDecode" => Some(1),
        "UltralyticsDetectorProvider" => Some(2),
        "FaceDetailer" => Some(6),
        "SaveImage" => Some(0),
        _ => None,
    }
}

fn is_allowed_checkpoint(name: &str) -> bool {
    name == CHECKPOINT_ANIMAGINE_V4
        || name == CHECKPOINT_ANIMAGINE_V31
        || name == CHECKPOINT_REALVISXL
}

fn validate_latent_size(inputs: &Map<String, Value>, node_id: &str) -> Result<(), String> {
    for key in ["width", "height"] {
        let value = inputs
            .get(key)
            .and_then(Value::as_u64)
            .ok_or_else(|| format!("节点 {node_id} 的 {key} 必须是整数。"))?;
        if !(16..=16384).contains(&value) || value % 8 != 0 {
            return Err(format!(
                "节点 {node_id} 的 {key}={value} 不合法：必须是 8 的倍数且在 16..16384。"
            ));
        }
    }
    Ok(())
}

fn validate_sampler_settings(inputs: &Map<String, Value>, node_id: &str) -> Result<(), String> {
    let steps = inputs
        .get("steps")
        .and_then(Value::as_u64)
        .ok_or_else(|| format!("节点 {node_id} 缺少合法 steps。"))?;
    if !(1..=150).contains(&steps) {
        return Err(format!("节点 {node_id} 的 steps={steps} 超出 1..150。"));
    }
    let cfg = inputs
        .get("cfg")
        .and_then(Value::as_f64)
        .ok_or_else(|| format!("节点 {node_id} 缺少合法 cfg。"))?;
    if !(0.0..=30.0).contains(&cfg) {
        return Err(format!("节点 {node_id} 的 cfg={cfg} 超出 0..30。"));
    }
    let denoise = inputs
        .get("denoise")
        .and_then(Value::as_f64)
        .ok_or_else(|| format!("节点 {node_id} 缺少合法 denoise。"))?;
    if !(0.0..=1.0).contains(&denoise) {
        return Err(format!("节点 {node_id} 的 denoise={denoise} 超出 0..1。"));
    }
    if inputs.get("seed").and_then(Value::as_u64).is_none() {
        return Err(format!("节点 {node_id} 缺少合法 seed。"));
    }
    let sampler = inputs
        .get("sampler_name")
        .and_then(Value::as_str)
        .ok_or_else(|| format!("节点 {node_id} 缺少 sampler_name。"))?;
    if !matches!(sampler, "euler_ancestral" | "dpmpp_2m") {
        return Err(format!("节点 {node_id} 使用了未允许的 sampler_name={sampler}。"));
    }
    let scheduler = inputs
        .get("scheduler")
        .and_then(Value::as_str)
        .ok_or_else(|| format!("节点 {node_id} 缺少 scheduler。"))?;
    if !matches!(scheduler, "normal" | "karras") {
        return Err(format!("节点 {node_id} 使用了未允许的 scheduler={scheduler}。"));
    }
    Ok(())
}

/// 校验 API prompt 的基本契约，防止把错误节点、悬空连线或任意模型路径交给 ComfyUI。
///
/// 这是所在模块自己的轻量校验，不依赖 ComfyUI 在线。
pub fn validate_graph(workflow: &Value) -> Result<(), String> {
    let nodes = workflow
        .as_object()
        .ok_or_else(|| "工作流顶层必须是 JSON 对象。".to_string())?;
    if nodes.is_empty() {
        return Err("工作流不能为空。".to_string());
    }

    let mut save_images = 0usize;
    for (id, raw_node) in nodes {
        let node = raw_node
            .as_object()
            .ok_or_else(|| format!("节点 {id} 必须是对象。"))?;
        let class_type = node
            .get("class_type")
            .and_then(Value::as_str)
            .ok_or_else(|| format!("节点 {id} 缺少 class_type。"))?;
        let required = required_inputs(class_type)
            .ok_or_else(|| format!("节点 {id} 使用了不允许的 class_type={class_type}。"))?;
        let inputs = node
            .get("inputs")
            .and_then(Value::as_object)
            .ok_or_else(|| format!("节点 {id} 的 inputs 必须是对象。"))?;

        for key in required {
            if !inputs.contains_key(*key) {
                return Err(format!("节点 {id}({class_type}) 缺少输入 {key}。"));
            }
        }

        for value in inputs.values() {
            let Value::Array(link) = value else {
                continue;
            };
            if link.len() != 2 {
                return Err(format!(
                    "节点 {id}({class_type}) 的连线必须是 [节点ID, 输出槽]。"
                ));
            }
            let target_id = link[0]
                .as_str()
                .ok_or_else(|| format!("节点 {id} 的连线目标不是字符串。"))?;
            let target_slot = link[1]
                .as_u64()
                .ok_or_else(|| format!("节点 {id} 的连线输出槽不是整数。"))?;
            if target_id == id {
                return Err(format!("节点 {id} 不能引用自身。"));
            }
            let target = nodes
                .get(target_id)
                .ok_or_else(|| format!("节点 {id} 引用了不存在的节点 {target_id}。"))?;
            let target_class = target
                .get("class_type")
                .and_then(Value::as_str)
                .ok_or_else(|| format!("节点 {target_id} 缺少 class_type。"))?;
            let outputs = output_count(target_class)
                .ok_or_else(|| format!("节点 {target_id} 的 class_type 不被支持。"))?;
            if target_slot >= outputs as u64 {
                return Err(format!(
                    "节点 {id} 引用了 {target_id} 的不存在输出槽 {target_slot}。"
                ));
            }
        }

        match class_type {
            "CheckpointLoaderSimple" => {
                let name = inputs
                    .get("ckpt_name")
                    .and_then(Value::as_str)
                    .ok_or_else(|| format!("节点 {id} 缺少 ckpt_name。"))?;
                if !is_allowed_checkpoint(name) {
                    return Err(format!("节点 {id} 使用了未安装/未允许的 checkpoint：{name}。"));
                }
            }
            "UltralyticsDetectorProvider" => {
                let name = inputs
                    .get("model_name")
                    .and_then(Value::as_str)
                    .ok_or_else(|| format!("节点 {id} 缺少 model_name。"))?;
                if name != HAND_DETECTOR.model_name() {
                    return Err(format!("节点 {id} 使用了未允许的检测模型：{name}。"));
                }
            }
            "EmptyLatentImage" | "LatentUpscale" => {
                validate_latent_size(inputs, id)?;
            }
            "KSampler" | "FaceDetailer" => {
                validate_sampler_settings(inputs, id)?;
            }
            "SaveImage" => {
                let prefix = inputs
                    .get("filename_prefix")
                    .and_then(Value::as_str)
                    .ok_or_else(|| format!("节点 {id} 缺少 filename_prefix。"))?;
                if prefix.is_empty()
                    || prefix.len() > 120
                    || prefix.chars().any(char::is_control)
                    || prefix.contains("..")
                    || prefix.contains('/')
                    || prefix.contains('\\')
                {
                    return Err(format!("节点 {id} 的 filename_prefix 不安全：{prefix}。"));
                }
                save_images += 1;
            }
            _ => {}
        }
    }

    if save_images != 1 {
        return Err(format!(
            "工作流必须且只能有一个 SaveImage 节点，当前有 {save_images} 个。"
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(model: Model, profile: Profile) -> PresetRequest {
        PresetRequest {
            model,
            profile,
            negative: String::new(),
            system_prompt: true,
            visible_text: false,
            seed: None,
            width: None,
            height: None,
        }
    }

    fn nodes_of<'a>(workflow: &'a Value, class_type: &str) -> Vec<&'a Value> {
        workflow
            .as_object()
            .expect("workflow object")
            .values()
            .filter(|node| {
                node.get("class_type").and_then(Value::as_str) == Some(class_type)
            })
            .collect()
    }

    fn one_of<'a>(workflow: &'a Value, class_type: &str) -> &'a Value {
        let nodes = nodes_of(workflow, class_type);
        assert_eq!(nodes.len(), 1, "expected exactly one {class_type}");
        nodes[0]
    }

    fn class_count(workflow: &Value, class_type: &str) -> usize {
        nodes_of(workflow, class_type).len()
    }

    fn id_of(workflow: &Value, class_type: &str) -> String {
        workflow
            .as_object()
            .expect("workflow object")
            .iter()
            .find_map(|(id, node)| {
                (node.get("class_type").and_then(Value::as_str) == Some(class_type))
                    .then(|| id.clone())
            })
            .unwrap_or_else(|| panic!("missing {class_type}"))
    }

    fn link_target(workflow: &Value, node_id: &str, input: &str) -> (String, u64) {
        let link = &workflow[node_id]["inputs"][input];
        assert!(link.is_array(), "{node_id}.{input} should be a link");
        (
            link[0].as_str().expect("link id").to_string(),
            link[1].as_u64().expect("link slot"),
        )
    }

    #[test]
    fn protocol_values_deserialize_exactly() {
        let parsed: PresetRequest = serde_json::from_value(json!({
            "model": "animagine_v31",
            "profile": "hd_hands",
            "negative": "bad hands",
            "system_prompt": false
        }))
        .unwrap();
        assert_eq!(parsed.model, Model::AnimagineV31);
        assert_eq!(parsed.profile, Profile::HdHands);
        assert_eq!(parsed.negative, "bad hands");
        assert!(!parsed.system_prompt);

        for (model, profile) in [
            ("animagine_v4", "fast"),
            ("animagine_v4", "fast_hands"),
            ("animagine_v31", "hd_hands"),
            ("realvisxl", "fast"),
        ] {
            let parsed: PresetRequest = serde_json::from_value(json!({
                "model": model,
                "profile": profile
            }))
            .unwrap();
            assert_eq!(parsed.model.as_str(), model);
            assert_eq!(parsed.profile.as_str(), profile);
            assert!(parsed.system_prompt);
            assert!(parsed.negative.is_empty());
        }

        assert!(serde_json::from_value::<PresetRequest>(json!({
            "model": "sdxl",
            "profile": "fast"
        }))
        .is_err());
        assert!(serde_json::from_value::<PresetRequest>(json!({
            "model": "animagine_v4",
            "profile": "turbo"
        }))
        .is_err());
    }

    #[test]
    fn default_is_v4_fast_hands() {
        let parsed = PresetRequest::default();
        assert_eq!(parsed.model, Model::AnimagineV4);
        assert_eq!(parsed.profile, Profile::FastHands);
        assert!(parsed.system_prompt);

        let workflow = build_preset(&parsed, "1girl, solo, hands on hips", 20261205).unwrap();
        assert_eq!(
            one_of(&workflow, "CheckpointLoaderSimple")["inputs"]["ckpt_name"],
            CHECKPOINT_ANIMAGINE_V4
        );
        assert_eq!(class_count(&workflow, "KSampler"), 1);
        assert_eq!(class_count(&workflow, "FaceDetailer"), 1);
        assert_eq!(class_count(&workflow, "UltralyticsDetectorProvider"), 1);
        validate_graph(&workflow).unwrap();
    }

    fn sized_request(model: Model, profile: Profile, width: u32, height: u32) -> PresetRequest {
        PresetRequest {
            model,
            profile,
            negative: String::new(),
            system_prompt: true,
            visible_text: false,
            seed: None,
            width: Some(width),
            height: Some(height),
        }
    }

    #[test]
    fn request_size_defaults_to_1024_and_rejects_bad_pairs() {
        let default = PresetRequest::default();
        assert_eq!(default.base_size().unwrap(), (1024, 1024));
        assert_eq!(default.hires_size().unwrap(), (1536, 1536));

        let mut half = PresetRequest::default();
        half.width = Some(832);
        assert!(half.base_size().is_err());
        assert!(half.hires_size().is_err());

        let mut odd = PresetRequest::default();
        odd.width = Some(1000);
        odd.height = Some(1000);
        assert!(odd.base_size().unwrap_err().contains("64 的倍数"));

        for (width, height) in [(64, 1024), (1024, 64), (8192, 1024), (1024, 8192)] {
            let mut request = PresetRequest::default();
            request.width = Some(width);
            request.height = Some(height);
            assert!(
                request.base_size().unwrap_err().contains("128..4096"),
                "{width}x{height} should be rejected"
            );
        }
    }

    #[test]
    fn portrait_size_drives_latent_and_proportional_hires() {
        let fast = build_preset(
            &sized_request(Model::AnimagineV4, Profile::Fast, 832, 1216),
            "1girl, solo",
            7,
        )
        .unwrap();
        let latent = one_of(&fast, "EmptyLatentImage");
        assert_eq!(latent["inputs"]["width"], 832);
        assert_eq!(latent["inputs"]["height"], 1216);
        assert_eq!(class_count(&fast, "LatentUpscale"), 0);
        validate_graph(&fast).unwrap();

        let hd = build_preset(
            &sized_request(Model::AnimagineV4, Profile::HdHands, 832, 1216),
            "1girl, solo",
            7,
        )
        .unwrap();
        let upscale = one_of(&hd, "LatentUpscale");
        // 1.5×后按 64 就近：832→1280、1216→1856，长宽比基本保持。
        assert_eq!(upscale["inputs"]["width"], 1280);
        assert_eq!(upscale["inputs"]["height"], 1856);
        assert_eq!(class_count(&hd, "FaceDetailer"), 1);
        validate_graph(&hd).unwrap();
    }

    #[test]
    fn hires_side_rounds_to_64_and_caps_at_3072() {
        assert_eq!(hires_side(1024), 1536);
        assert_eq!(hires_side(512), 768);
        assert_eq!(hires_side(1344), 2048);
        assert_eq!(hires_side(2048), 3072);
        // 4096 基层虽然会被 hd 放大到 6144，但这里必须被硬上限夹住。
        assert_eq!(hires_side(4096), HIRES_MAX_SIZE);
    }

    #[test]
    fn fast_uses_24_or_26_steps_at_1024() {
        for (model, steps) in [
            (Model::AnimagineV4, 24u64),
            (Model::AnimagineV31, 26u64),
        ] {
            let workflow = build_preset(&request(model, Profile::Fast), "1girl, solo", 7).unwrap();
            assert_eq!(
                one_of(&workflow, "CheckpointLoaderSimple")["inputs"]["ckpt_name"],
                model.checkpoint()
            );
            assert_eq!(one_of(&workflow, "EmptyLatentImage")["inputs"]["width"], 1024);
            assert_eq!(one_of(&workflow, "EmptyLatentImage")["inputs"]["height"], 1024);
            assert_eq!(one_of(&workflow, "EmptyLatentImage")["inputs"]["batch_size"], 1);
            assert_eq!(one_of(&workflow, "KSampler")["inputs"]["steps"], steps);
            assert_eq!(one_of(&workflow, "KSampler")["inputs"]["denoise"], 1.0);
            assert_eq!(class_count(&workflow, "FaceDetailer"), 0);
            assert_eq!(class_count(&workflow, "LatentUpscale"), 0);
            assert_eq!(class_count(&workflow, "SaveImage"), 1);
            validate_graph(&workflow).unwrap();
        }
    }

    #[test]
    fn fast_hands_refines_detected_hands_before_save() {
        let workflow =
            build_preset(&request(Model::AnimagineV4, Profile::FastHands), "1girl, hand up", 99)
                .unwrap();
        let detector = one_of(&workflow, "UltralyticsDetectorProvider");
        assert_eq!(detector["inputs"]["model_name"], HAND_DETECTOR_MODEL);

        let detailer = one_of(&workflow, "FaceDetailer");
        assert_eq!(detailer["inputs"]["steps"], HAND_REFINE_STEPS);
        assert_eq!(detailer["inputs"]["denoise"], HAND_REFINE_DENOISE);
        assert_eq!(detailer["inputs"]["bbox_threshold"], HAND_BBOX_THRESHOLD);
        assert_eq!(detailer["inputs"]["guide_size"], HAND_GUIDE_SIZE);
        assert_eq!(detailer["inputs"]["max_size"], HAND_MAX_SIZE);
        assert_eq!(detailer["inputs"]["positive"], json!(["2", 0]));
        assert_eq!(detailer["inputs"]["negative"], json!(["3", 0]));

        let detailer_id = id_of(&workflow, "FaceDetailer");
        let decode_id = id_of(&workflow, "VAEDecode");
        assert_eq!(link_target(&workflow, &detailer_id, "image").0, decode_id);

        let detector_id = id_of(&workflow, "UltralyticsDetectorProvider");
        assert_eq!(
            link_target(&workflow, &detailer_id, "bbox_detector"),
            (detector_id, 0)
        );

        let save = one_of(&workflow, "SaveImage");
        assert_eq!(save["inputs"]["images"], json!([detailer_id, 0]));
        assert_eq!(class_count(&workflow, "LatentUpscale"), 0);
        validate_graph(&workflow).unwrap();
    }

    #[test]
    fn hd_upscales_latent_then_low_denoise_then_hands() {
        let workflow =
            build_preset(&request(Model::AnimagineV31, Profile::HdHands), "1girl, full body", 5)
                .unwrap();
        assert_eq!(class_count(&workflow, "KSampler"), 2);
        let samplers = nodes_of(&workflow, "KSampler");
        let base = samplers
            .iter()
            .find(|node| node["inputs"]["denoise"] == 1.0)
            .expect("base sampler");
        let hires = samplers
            .iter()
            .find(|node| node["inputs"]["denoise"] != 1.0)
            .expect("hires sampler");
        let hires_denoise = hires["inputs"]["denoise"].as_f64().unwrap();
        assert!(hires_denoise < 0.6, "hires denoise should be low");
        assert_eq!(hires["inputs"]["steps"], HIRES_STEPS);
        assert_eq!(base["inputs"]["steps"], 26);

        let upscale = one_of(&workflow, "LatentUpscale");
        assert_eq!(upscale["inputs"]["width"], 1536);
        assert_eq!(upscale["inputs"]["height"], 1536);
        assert_eq!(upscale["inputs"]["upscale_method"], "nearest-exact");

        let upscale_id = id_of(&workflow, "LatentUpscale");
        // id_of returns the first KSampler; locate the actual hires node id.
        let hires_id = workflow
            .as_object()
            .unwrap()
            .iter()
            .find_map(|(id, node)| {
                (node["class_type"] == "KSampler"
                    && node["inputs"]["denoise"].as_f64() == Some(hires_denoise))
                .then(|| id.clone())
            })
            .unwrap();
        assert_eq!(link_target(&workflow, &hires_id, "latent_image").0, upscale_id);

        let detailer_id = id_of(&workflow, "FaceDetailer");
        let decode_id = id_of(&workflow, "VAEDecode");
        assert_eq!(link_target(&workflow, &detailer_id, "image").0, decode_id);
        assert_eq!(class_count(&workflow, "SaveImage"), 1);
        assert_eq!(class_count(&workflow, "FaceDetailer"), 1);
        validate_graph(&workflow).unwrap();
    }

    #[test]
    fn system_prompt_is_prepended_and_user_prompt_kept_after_it() {
        let mut req = request(Model::AnimagineV4, Profile::Fast);
        req.negative = "user negative".to_string();
        let workflow = build_preset(&req, "1girl, solo, hand up", 1).unwrap();
        let positive = workflow["2"]["inputs"]["text"].as_str().unwrap();
        assert_eq!(
            positive,
            format!("{SYSTEM_ANIMAGINE_V4_POSITIVE}, 1girl, solo, hand up")
        );
        assert_eq!(
            workflow["3"]["inputs"]["text"],
            format!("{SYSTEM_ANIMAGINE_V4_NEGATIVE}, user negative")
        );

        let v31 = build_preset(&request(Model::AnimagineV31, Profile::Fast), "1girl", 1).unwrap();
        let v31_positive = v31["2"]["inputs"]["text"].as_str().unwrap();
        assert!(v31_positive.starts_with(SYSTEM_ANIMAGINE_V31_POSITIVE));
        assert_ne!(SYSTEM_ANIMAGINE_V4_POSITIVE, SYSTEM_ANIMAGINE_V31_POSITIVE);
    }

    #[test]
    fn lettering_omits_only_builtin_text_and_retains_user_exclusions() {
        let mut req = request(Model::AnimagineV4, Profile::Fast);
        req.visible_text = true;
        req.negative = "illegible text".into();
        let graph = build_preset(&req, "a sign reading MOON", 0).unwrap();
        let tags: Vec<_> = graph["3"]["inputs"]["text"].as_str().unwrap().split(", ").collect();
        assert!(!tags.contains(&"text"));
        assert!(tags.contains(&"watermark"));
        assert!(tags.contains(&"illegible text"));
    }

    #[test]
    fn system_positive_presets_are_model_specific_and_theme_free() {
        let presets = [
            SYSTEM_ANIMAGINE_V4_POSITIVE,
            SYSTEM_ANIMAGINE_V31_POSITIVE,
            SYSTEM_REALVISXL_POSITIVE,
        ];
        assert_ne!(presets[0], presets[1]);
        assert_ne!(presets[0], presets[2]);
        assert_ne!(presets[1], presets[2]);
        for preset in presets {
            assert!(!preset.trim().is_empty());
            // 默认预设只绑定模型质量/画风，不绑定具体主题或人物。
            for theme in ["1girl", "1boy", "solo", "landscape", "school uniform"] {
                assert!(
                    !preset.to_ascii_lowercase().contains(theme),
                    "{preset:?} should not contain theme {theme:?}"
                );
            }
        }
        assert!(SYSTEM_ANIMAGINE_V4_POSITIVE.contains("masterpiece"));
        assert!(SYSTEM_ANIMAGINE_V31_POSITIVE.contains("masterpiece"));
        assert!(SYSTEM_REALVISXL_POSITIVE.contains("photorealistic"));
    }

    #[test]
    fn system_prompt_off_keeps_user_text_verbatim() {
        let mut req = request(Model::AnimagineV4, Profile::Fast);
        req.system_prompt = false;
        req.negative = "  bad hands , ".to_string();
        let workflow =
            build_preset(&req, "  , 1girl, solo , ", 1).unwrap();
        assert_eq!(workflow["2"]["inputs"]["text"], "  , 1girl, solo , ");
        assert_eq!(workflow["3"]["inputs"]["text"], "  bad hands , ");
    }

    #[test]
    fn system_prompt_off_uses_only_user_text_and_allows_negative_only() {
        let mut req = request(Model::AnimagineV4, Profile::FastHands);
        req.system_prompt = false;
        req.negative = "bad hands, low quality".to_string();
        let workflow = build_preset(&req, "1girl, solo", 3).unwrap();
        let texts: Vec<&str> = nodes_of(&workflow, "CLIPTextEncode")
            .into_iter()
            .filter_map(|node| node["inputs"]["text"].as_str())
            .collect();
        assert!(texts.contains(&"1girl, solo"));
        assert!(texts.contains(&"bad hands, low quality"));
        assert!(!texts.iter().any(|text| text.contains("masterpiece")));

        // 正向-only
        req.negative.clear();
        let workflow = build_preset(&req, "1girl, solo", 3).unwrap();
        let texts: Vec<&str> = nodes_of(&workflow, "CLIPTextEncode")
            .into_iter()
            .filter_map(|node| node["inputs"]["text"].as_str())
            .collect();
        assert!(texts.contains(&"1girl, solo"));
        assert!(texts.contains(&""));

        // 负面-only：正向为空也必须构造成功，负向原样保留。
        req.negative = "bad hands".to_string();
        let workflow = build_preset(&req, "", 3).unwrap();
        assert_eq!(workflow["2"]["inputs"]["text"], "");
        assert!(nodes_of(&workflow, "CLIPTextEncode")
            .into_iter()
            .any(|node| node["inputs"]["text"] == "bad hands"));
        assert_eq!(class_count(&workflow, "FaceDetailer"), 1);
        validate_graph(&workflow).unwrap();
    }

    #[test]
    fn realvisxl_keeps_only_fast() {
        let workflow = build_preset(&request(Model::RealVisXl, Profile::Fast), "portrait", 8)
            .unwrap();
        assert_eq!(
            one_of(&workflow, "CheckpointLoaderSimple")["inputs"]["ckpt_name"],
            CHECKPOINT_REALVISXL
        );
        assert_eq!(one_of(&workflow, "KSampler")["inputs"]["steps"], 28);
        assert_eq!(one_of(&workflow, "KSampler")["inputs"]["sampler_name"], "dpmpp_2m");
        assert_eq!(class_count(&workflow, "FaceDetailer"), 0);
        let positive = workflow["2"]["inputs"]["text"].as_str().unwrap();
        assert!(positive.starts_with(SYSTEM_REALVISXL_POSITIVE));

        for profile in [Profile::FastHands, Profile::HdHands] {
            let error = build_preset(&request(Model::RealVisXl, profile), "portrait", 8)
                .expect_err("RealVisXL should reject hands profiles");
            assert!(error.contains("fast"));
        }
    }

    #[test]
    fn segment_seeds_are_deterministic_distinct_and_based_on_input_seed() {
        let workflow = build_preset(
            &request(Model::AnimagineV4, Profile::HdHands),
            "1girl, full body",
            12345,
        )
        .unwrap();
        let samplers = nodes_of(&workflow, "KSampler");
        let base_seed = samplers
            .iter()
            .find(|node| node["inputs"]["denoise"] == 1.0)
            .unwrap()["inputs"]["seed"]
            .as_u64()
            .unwrap();
        let hires_seed = samplers
            .iter()
            .find(|node| node["inputs"]["denoise"] != 1.0)
            .unwrap()["inputs"]["seed"]
            .as_u64()
            .unwrap();
        let hand_seed = one_of(&workflow, "FaceDetailer")["inputs"]["seed"]
            .as_u64()
            .unwrap();
        assert_eq!(base_seed, 12345);
        assert_ne!(base_seed, hires_seed);
        assert_ne!(base_seed, hand_seed);
        assert_ne!(hires_seed, hand_seed);

        let repeated = build_preset(
            &request(Model::AnimagineV4, Profile::HdHands),
            "1girl, full body",
            12345,
        )
        .unwrap();
        assert_eq!(workflow, repeated);

        let fast_hands = build_preset(
            &request(Model::AnimagineV4, Profile::FastHands),
            "1girl, hand up",
            12345,
        )
        .unwrap();
        let fast_hand_seed = one_of(&fast_hands, "FaceDetailer")["inputs"]["seed"]
            .as_u64()
            .unwrap();
        assert_ne!(fast_hand_seed, 12345);
    }

    #[test]
    fn every_supported_combination_passes_validation() {
        for model in [Model::AnimagineV4, Model::AnimagineV31, Model::RealVisXl] {
            for profile in [Profile::Fast, Profile::FastHands, Profile::HdHands] {
                let req = request(model, profile);
                let result = build_preset(&req, "1girl, solo", 42);
                if model == Model::RealVisXl && profile != Profile::Fast {
                    assert!(result.is_err());
                } else {
                    let workflow = result.unwrap();
                    validate_graph(&workflow).unwrap();
                    let text = serde_json::to_string(&workflow).unwrap();
                    assert!(!text.contains("LoadImage"));
                    assert!(!text.contains("http://"));
                    assert!(!text.contains("https://"));
                }
            }
        }
    }

    #[test]
    fn graph_validation_rejects_unsafe_or_malformed_nodes() {
        let valid =
            build_preset(&request(Model::AnimagineV4, Profile::FastHands), "1girl", 1).unwrap();

        let mut unknown = valid.clone();
        unknown["8"]["class_type"] = json!("EvilDetailer");
        assert!(validate_graph(&unknown).is_err());

        let mut missing = valid.clone();
        missing["5"]["inputs"].as_object_mut().unwrap().remove("steps");
        assert!(validate_graph(&missing).is_err());

        let mut dangling = valid.clone();
        dangling["2"]["inputs"]["clip"] = json!(["99", 0]);
        assert!(validate_graph(&dangling).is_err());

        let mut bad_checkpoint = valid.clone();
        bad_checkpoint["1"]["inputs"]["ckpt_name"] = json!("C:\\tmp\\evil.safetensors");
        assert!(validate_graph(&bad_checkpoint).is_err());

        let mut bad_detector = valid.clone();
        bad_detector["7"]["inputs"]["model_name"] = json!("bbox/evil.pt");
        assert!(validate_graph(&bad_detector).is_err());

        let mut bad_prefix = valid.clone();
        bad_prefix["9"]["inputs"]["filename_prefix"] = json!("../escape");
        assert!(validate_graph(&bad_prefix).is_err());

        let mut no_save = valid.clone();
        no_save.as_object_mut().unwrap().remove("9");
        assert!(validate_graph(&no_save).is_err());

        let mut bad_sampler = valid.clone();
        bad_sampler["5"]["inputs"]["sampler_name"] = json!("made_up_sampler");
        assert!(validate_graph(&bad_sampler).is_err());

        validate_graph(&valid).unwrap();
    }
}
