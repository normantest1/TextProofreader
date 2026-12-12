use serde::{Deserialize, Serialize};

pub const OPENCODE_GO_BASE_URL: &str = "https://opencode.ai/zen/go/v1";
pub const OPENCODE_GO_MODELS_URL: &str = "https://opencode.ai/inference/go/v1/models";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ActiveProvider {
    OpencodeGo,
    Custom,
}

impl Default for ActiveProvider {
    fn default() -> Self {
        Self::OpencodeGo
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DetectionStyle {
    Gentle,
    Strict,
}

impl Default for DetectionStyle {
    fn default() -> Self {
        Self::Gentle
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FormatStyle {
    WebNovel,
    Traditional,
}

impl Default for FormatStyle {
    fn default() -> Self {
        Self::WebNovel
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BatchCheckMode {
    BothConcurrent,
    BothCombined,
    TyposOnly,
    GrammarOnly,
}

impl Default for BatchCheckMode {
    fn default() -> Self {
        Self::BothConcurrent
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CheckStatus {
    Idle,
    Checking,
    Done,
    Error,
}

impl Default for CheckStatus {
    fn default() -> Self {
        Self::Idle
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ThinkingHint {
    pub supports_thinking: bool,
    pub recommended_level: String,
    pub available_levels: Vec<String>,
    pub hint_text: String,
}

impl Default for ThinkingHint {
    fn default() -> Self {
        Self {
            supports_thinking: true,
            recommended_level: "low".to_string(),
            available_levels: vec![
                "auto".to_string(),
                "off".to_string(),
                "low".to_string(),
                "medium".to_string(),
                "high".to_string(),
            ],
            hint_text: "可根据模型能力选择思考等级（校对推荐“低”或“自动”）".to_string(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ModelCatalogItem {
    pub id: String,
    pub display_name: String,
    pub recommended_api: String,
    pub api_base_url: String,
    pub thinking_hint: ThinkingHint,
}

impl Default for ModelCatalogItem {
    fn default() -> Self {
        Self {
            id: String::new(),
            display_name: String::new(),
            recommended_api: String::new(),
            api_base_url: String::new(),
            thinking_hint: ThinkingHint::default(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ProviderConfig {
    pub base_url: String,
    pub api_key: String,
    pub model: String,
    pub favorite_models: Vec<String>,
    pub available_models: Vec<ModelCatalogItem>,
    pub thinking_level: String,
}

impl Default for ProviderConfig {
    fn default() -> Self {
        Self {
            base_url: String::new(),
            api_key: String::new(),
            model: String::new(),
            favorite_models: Vec::new(),
            available_models: Vec::new(),
            thinking_level: "low".to_string(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AppSettings {
    pub active_provider: ActiveProvider,
    pub opencode_go: ProviderConfig,
    pub custom: ProviderConfig,
    pub detection_style: DetectionStyle,
    pub format_style: FormatStyle,
    pub max_chunk_chars: usize,
    pub batch_concurrency: usize,
    pub batch_check_mode: BatchCheckMode,
    pub font_family: String,
    pub font_size: u16,
    pub background_theme: String,
}

impl Default for AppSettings {
    fn default() -> Self {
        let default_go_models = vec![
            "deepseek-v4.1-flash",
            "deepseek-v4-pro",
            "glm-5.4",
            "glm-5.3-flash",
            "glm-5.3",
            "kimi-k3.1-pro",
            "kimi-k3",
            "mimo-v2.6-flash",
            "mimo-v2.6-pro",
            "minimax-m4",
            "minimax-m3.1-flash",
            "qwen4-max",
        ]
        .into_iter()
        .map(|id| ModelCatalogItem {
            id: id.to_string(),
            display_name: id.to_string(),
            recommended_api: String::new(),
            api_base_url: String::new(),
            thinking_hint: infer_thinking_hint_for_model(id, None, None),
        })
        .collect();

        Self {
            active_provider: ActiveProvider::OpencodeGo,
            opencode_go: ProviderConfig {
                base_url: OPENCODE_GO_BASE_URL.to_string(),
                api_key: String::new(),
                model: "deepseek-v4.1-flash".to_string(),
                favorite_models: vec![
                    "deepseek-v4.1-flash".to_string(),
                    "glm-5.4".to_string(),
                ],
                available_models: default_go_models,
                thinking_level: "low".to_string(),
            },
            custom: ProviderConfig {
                base_url: String::new(),
                api_key: String::new(),
                model: String::new(),
                favorite_models: Vec::new(),
                available_models: Vec::new(),
                thinking_level: "auto".to_string(),
            },
            detection_style: DetectionStyle::Gentle,
            format_style: FormatStyle::WebNovel,
            max_chunk_chars: 4500,
            batch_concurrency: 3,
            batch_check_mode: BatchCheckMode::BothConcurrent,
            font_family: "Microsoft YaHei".to_string(),
            font_size: 16,
            background_theme: "white".to_string(),
        }
    }
}

fn level_label_cn(lvl: &str) -> &str {
    match lvl {
        "auto" => "自动",
        "off" | "none" => "关闭",
        "minimal" => "极低",
        "low" => "低",
        "medium" => "中",
        "high" => "高",
        "xhigh" => "超高",
        "max" => "极高",
        _ => lvl,
    }
}

/// Infer sensible thinking level guidance from a model identifier and optional provider metadata.
pub fn infer_thinking_hint_for_model(
    model_id: &str,
    supports_reasoning_meta: Option<bool>,
    supported_efforts: Option<&[String]>,
) -> ThinkingHint {
    let lower = model_id.trim().to_ascii_lowercase();

    if let Some(efforts) = supported_efforts {
        if !efforts.is_empty() {
            let mut levels = vec!["auto".to_string()];
            for e in efforts {
                let norm = match e.as_str() {
                    "none" => "off".to_string(),
                    other => other.to_string(),
                };
                if !levels.contains(&norm) {
                    levels.push(norm);
                }
            }
            let recommended = if levels.contains(&"low".to_string()) {
                "low".to_string()
            } else if levels.contains(&"off".to_string()) {
                "off".to_string()
            } else if levels.contains(&"medium".to_string()) {
                "medium".to_string()
            } else if levels.contains(&"high".to_string()) {
                "high".to_string()
            } else {
                "auto".to_string()
            };
            let labels: Vec<&str> = levels
                .iter()
                .filter(|l| *l != "auto")
                .map(|l| level_label_cn(l))
                .collect();
            let hint_text = format!(
                "该模型接口声明支持思考等级：{}；校对推荐选“{}”。",
                labels.join(" / "),
                level_label_cn(&recommended)
            );
            return ThinkingHint {
                supports_thinking: supports_reasoning_meta.unwrap_or(true),
                recommended_level: recommended,
                available_levels: levels,
                hint_text,
            };
        }
    }

    if lower.is_empty() {
        return ThinkingHint::default();
    }

    if lower.contains("deepseek-v4")
        || lower.contains("deepseek-r")
        || lower.contains("reasoner")
        || lower.contains("qwq")
    {
        return ThinkingHint {
            supports_thinking: true,
            recommended_level: "low".to_string(),
            available_levels: vec![
                "auto".to_string(),
                "low".to_string(),
                "high".to_string(),
                "max".to_string(),
            ],
            hint_text: "深度推理模型：建议选“低”或“自动”，校对兼顾速度与准确率；复杂病句可选“高”。".to_string(),
        };
    }

    if lower.contains("glm-5")
        || lower.contains("glm-4.5")
        || lower.contains("kimi-k")
        || lower.contains("mimo-v2")
        || lower.contains("qwen3")
        || lower.contains("qwen4")
    {
        return ThinkingHint {
            supports_thinking: true,
            recommended_level: "low".to_string(),
            available_levels: vec![
                "auto".to_string(),
                "off".to_string(),
                "low".to_string(),
                "medium".to_string(),
                "high".to_string(),
                "max".to_string(),
            ],
            hint_text: "支持思考调节模型：日常错别字推荐“低”或“自动”，深度语法检查可选“高”。".to_string(),
        };
    }

    if lower.starts_with("o1")
        || lower.starts_with("o3")
        || lower.starts_with("o4")
        || lower.contains("/o1")
        || lower.contains("/o3")
        || lower.contains("/o4")
        || lower.contains("gpt-5")
        || lower.contains("gpt-6")
        || lower.contains("grok-4")
    {
        return ThinkingHint {
            supports_thinking: true,
            recommended_level: "low".to_string(),
            available_levels: vec![
                "auto".to_string(),
                "off".to_string(),
                "low".to_string(),
                "medium".to_string(),
                "high".to_string(),
                "xhigh".to_string(),
            ],
            hint_text: "推理系列模型：支持 low / medium / high 思考强度，日常校对建议选“低”。".to_string(),
        };
    }

    if lower.contains("claude")
        && (lower.contains("3-7")
            || lower.contains("3.7")
            || lower.contains("sonnet-4")
            || lower.contains("opus-4")
            || lower.contains("haiku-4")
            || lower.contains("haiku-5")
            || lower.contains("-4")
            || lower.contains("-5"))
    {
        return ThinkingHint {
            supports_thinking: true,
            recommended_level: "low".to_string(),
            available_levels: vec![
                "auto".to_string(),
                "off".to_string(),
                "low".to_string(),
                "medium".to_string(),
                "high".to_string(),
            ],
            hint_text: "Claude 思考系列：支持开启扩展思考，常规润色与纠错推荐“关闭”或“低”。".to_string(),
        };
    }

    if lower.contains("gemini-2.5") || lower.contains("gemini-3") || lower.contains("gemini-4") {
        return ThinkingHint {
            supports_thinking: true,
            recommended_level: "low".to_string(),
            available_levels: vec![
                "auto".to_string(),
                "off".to_string(),
                "low".to_string(),
                "medium".to_string(),
                "high".to_string(),
            ],
            hint_text: "Gemini 思考系列模型：支持调节思考等级，日常校对推荐“低”。".to_string(),
        };
    }

    if lower.contains("gpt-4o")
        || lower.contains("gpt-4-turbo")
        || lower.contains("gpt-3.5")
        || lower.contains("deepseek-chat")
        || lower.contains("deepseek-v3")
        || supports_reasoning_meta == Some(false)
    {
        return ThinkingHint {
            supports_thinking: false,
            recommended_level: "off".to_string(),
            available_levels: vec!["off".to_string(), "auto".to_string()],
            hint_text: "非推理对话模型：通常不支持额外思考等级，建议保持“关闭”或“自动”。".to_string(),
        };
    }

    if supports_reasoning_meta == Some(true) {
        return ThinkingHint {
            supports_thinking: true,
            recommended_level: "low".to_string(),
            available_levels: vec![
                "auto".to_string(),
                "off".to_string(),
                "low".to_string(),
                "medium".to_string(),
                "high".to_string(),
            ],
            hint_text: "该模型接口标记支持思考模式，推荐选择“低”或“自动”。".to_string(),
        };
    }

    ThinkingHint {
        supports_thinking: true,
        recommended_level: "auto".to_string(),
        available_levels: vec![
            "auto".to_string(),
            "off".to_string(),
            "low".to_string(),
            "medium".to_string(),
            "high".to_string(),
        ],
        hint_text: "未识别的自定义模型：默认建议选“自动”（若接口不支持思考参数会自动兼容回退）。".to_string(),
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct TypoIssue {
    pub id: String,
    pub wrong: String,
    pub suggestion: String,
    pub context: String,
    pub reason: String,
    pub start: usize,
    pub end: usize,
    pub ignored: bool,
}

impl Default for TypoIssue {
    fn default() -> Self {
        Self {
            id: String::new(),
            wrong: String::new(),
            suggestion: String::new(),
            context: String::new(),
            reason: String::new(),
            start: 0,
            end: 0,
            ignored: false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct GrammarIssue {
    pub id: String,
    pub original: String,
    pub suggestion: String,
    pub reason: String,
    pub start: usize,
    pub end: usize,
    pub ignored: bool,
}

impl Default for GrammarIssue {
    fn default() -> Self {
        Self {
            id: String::new(),
            original: String::new(),
            suggestion: String::new(),
            reason: String::new(),
            start: 0,
            end: 0,
            ignored: false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Chapter {
    pub id: String,
    pub title: String,
    pub content: String,
    pub typo_status: CheckStatus,
    pub typo_error: Option<String>,
    pub typos: Vec<TypoIssue>,
    pub grammar_status: CheckStatus,
    pub grammar_error: Option<String>,
    pub grammars: Vec<GrammarIssue>,
}

impl Default for Chapter {
    fn default() -> Self {
        Self {
            id: uuid::Uuid::new_v4().to_string(),
            title: "未命名文章".to_string(),
            content: String::new(),
            typo_status: CheckStatus::Idle,
            typo_error: None,
            typos: Vec::new(),
            grammar_status: CheckStatus::Idle,
            grammar_error: None,
            grammars: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct WorkspaceState {
    pub chapters: Vec<Chapter>,
    pub active_chapter_id: String,
    pub sidebar_open: bool,
    pub last_saved_at: String,
}

impl Default for WorkspaceState {
    fn default() -> Self {
        let initial = Chapter {
            id: uuid::Uuid::new_v4().to_string(),
            title: "正文".to_string(),
            content: String::new(),
            ..Default::default()
        };
        let active_id = initial.id.clone();
        Self {
            chapters: vec![initial],
            active_chapter_id: active_id,
            sidebar_open: false,
            last_saved_at: String::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BatchProgressEvent {
    pub current_index: usize,
    pub total: usize,
    pub chapter_id: String,
    pub chapter_title: String,
    pub stage: String,
}
