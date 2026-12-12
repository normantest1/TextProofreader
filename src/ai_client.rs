use crate::models::{
    infer_thinking_hint_for_model, ActiveProvider, AppSettings, DetectionStyle, GrammarIssue,
    ModelCatalogItem, ProviderConfig, TypoIssue, OPENCODE_GO_BASE_URL, OPENCODE_GO_MODELS_URL,
};
use crate::text_ops::{chunk_text_by_paragraphs, locate_char_span};
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::HashSet;
use std::error::Error as _;
use std::time::Duration;

const APP_USER_AGENT: &str = "text-proofreader/0.1.0";

fn format_reqwest_error(prefix: &str, err: &reqwest::Error) -> String {
    let mut parts = vec![err.to_string()];
    let mut cur = err.source();
    while let Some(src) = cur {
        let msg = src.to_string();
        if !parts.last().map(|p| p == &msg).unwrap_or(false) {
            parts.push(msg);
        }
        cur = src.source();
    }
    format!("{}: {}", prefix, parts.join(" -> "))
}

fn build_http_client() -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .user_agent(APP_USER_AGENT)
        .timeout(Duration::from_secs(180))
        .connect_timeout(Duration::from_secs(25))
        .pool_max_idle_per_host(4)
        .build()
        .map_err(|e| format!("初始化网络客户端失败: {}", e))
}

/// Normalize user-entered OpenAI-compatible base URL into a clean root prefix (without trailing slash or /chat/completions).
pub fn normalize_base_url(raw: &str) -> Result<String, String> {
    let mut url = raw.trim().trim_end_matches('/').to_string();
    if url.is_empty() {
        return Err("Base URL 不能为空".to_string());
    }
    if !url.starts_with("http://") && !url.starts_with("https://") {
        url = format!("https://{}", url);
    }

    for suffix in ["/chat/completions", "/completions", "/messages", "/models"] {
        if url.ends_with(suffix) {
            url = url[..url.len() - suffix.len()].trim_end_matches('/').to_string();
        }
    }

    if let Some(scheme_pos) = url.find("://") {
        let after_scheme = &url[scheme_pos + 3..];
        if !after_scheme.contains('/') {
            url.push_str("/v1");
        }
    }

    Ok(url)
}

fn is_opencode_anthropic_model(model: &str, cached_api: Option<&str>) -> bool {
    if let Some(api) = cached_api {
        if api == "messages" {
            return true;
        }
        if api == "chat-completions" || api == "responses" {
            return false;
        }
    }
    let lower = model.trim().to_ascii_lowercase();
    lower.starts_with("minimax-m3") && !lower.contains("flash")
        || lower.starts_with("qwen3")
        || lower.starts_with("qwen4")
        || lower.starts_with("claude")
}

pub fn active_profile(settings: &AppSettings) -> (&ProviderConfig, bool) {
    match settings.active_provider {
        ActiveProvider::OpencodeGo => (&settings.opencode_go, true),
        ActiveProvider::Custom => (&settings.custom, false),
    }
}

pub async fn fetch_models(
    is_opencode_go: bool,
    base_url: &str,
    api_key: &str,
) -> Result<Vec<ModelCatalogItem>, String> {
    let client = build_http_client()?;
    let key = api_key.trim();

    if is_opencode_go {
        let mut collected: Vec<ModelCatalogItem> = Vec::new();
        let mut seen: HashSet<String> = HashSet::new();

        let endpoints = [
            OPENCODE_GO_MODELS_URL.to_string(),
            format!("{}/models", OPENCODE_GO_BASE_URL),
        ];

        for ep in endpoints {
            let mut req = client.get(&ep);
            if !key.is_empty() {
                req = req.bearer_auth(key);
            }
            if let Ok(resp) = req.send().await {
                if resp.status().is_success() {
                    if let Ok(val) = resp.json::<Value>().await {
                        parse_models_json(&val, &mut collected, &mut seen, true);
                    }
                } else if resp.status().as_u16() == 401 || resp.status().as_u16() == 403 {
                    if !key.is_empty() {
                        return Err("OpenCode Go API Key 无效或无权限（401/403）".to_string());
                    }
                }
            }
            if !collected.is_empty() {
                break;
            }
        }

        if collected.is_empty() {
            let curated = [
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
            ];
            for id in curated {
                if seen.insert(id.to_string()) {
                    collected.push(ModelCatalogItem {
                        id: id.to_string(),
                        display_name: id.to_string(),
                        recommended_api: String::new(),
                        api_base_url: String::new(),
                        thinking_hint: infer_thinking_hint_for_model(id, None, None),
                    });
                }
            }
        }

        return Ok(collected);
    }

    let normalized = normalize_base_url(base_url)?;
    let models_url = format!("{}/models", normalized);

    let mut req = client.get(&models_url);
    if !key.is_empty() {
        req = req.bearer_auth(key);
    }
    let resp = req
        .send()
        .await
        .map_err(|e| format_reqwest_error(&format!("请求模型列表失败 ({})", models_url), &e))?;

    let status = resp.status();
    let body_text = resp
        .text()
        .await
        .map_err(|e| format!("读取模型列表响应失败: {}", e))?;

    if !status.is_success() {
        return Err(format!(
            "获取模型列表失败（HTTP {}）：{}",
            status.as_u16(),
            truncate_err(&body_text, 200)
        ));
    }

    let val: Value = serde_json::from_str(&body_text)
        .map_err(|e| format!("解析模型列表 JSON 失败: {}", e))?;

    let mut collected = Vec::new();
    let mut seen = HashSet::new();
    parse_models_json(&val, &mut collected, &mut seen, false);

    if collected.is_empty() {
        return Err("接口返回成功，但未发现可用模型，请手动输入模型名称".to_string());
    }

    collected.sort_by(|a, b| a.id.cmp(&b.id));
    Ok(collected)
}

fn parse_models_json(
    val: &Value,
    out: &mut Vec<ModelCatalogItem>,
    seen: &mut HashSet<String>,
    filter_non_chat: bool,
) {
    let arr = val
        .get("data")
        .and_then(|d| d.as_array())
        .or_else(|| val.get("models").and_then(|d| d.as_array()))
        .or_else(|| val.as_array());

    if let Some(items) = arr {
        for item in items {
            if filter_non_chat {
                if let Some(t) = item.get("type").and_then(|v| v.as_str()) {
                    if t != "chat" {
                        continue;
                    }
                }
            }

            let id = item
                .get("id")
                .and_then(|v| v.as_str())
                .or_else(|| item.get("name").and_then(|v| v.as_str()))
                .unwrap_or("")
                .trim();

            if id.is_empty() || !seen.insert(id.to_string()) {
                continue;
            }

            let display = item
                .get("name")
                .and_then(|v| v.as_str())
                .or_else(|| item.get("display_name").and_then(|v| v.as_str()))
                .unwrap_or(id)
                .to_string();

            let recommended_api = item
                .get("recommended_api")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();

            let api_base_url = if !recommended_api.is_empty() {
                item.get("api")
                    .and_then(|a| a.get(&recommended_api))
                    .and_then(|ep| ep.get("base_url"))
                    .and_then(|u| u.as_str())
                    .unwrap_or("")
                    .to_string()
            } else {
                String::new()
            };

            let reasoning_meta = item
                .get("capabilities")
                .and_then(|c| c.get("reasoning"))
                .and_then(|r| r.get("supported"))
                .and_then(|v| v.as_bool())
                .or_else(|| item.get("reasoning").and_then(|v| v.as_bool()))
                .or_else(|| {
                    item.get("supported_parameters")
                        .and_then(|v| v.as_array())
                        .map(|p| p.iter().any(|x| x.as_str() == Some("reasoning")))
                });

            let supported_efforts: Option<Vec<String>> = item
                .get("capabilities")
                .and_then(|c| c.get("reasoning"))
                .and_then(|r| r.get("effort"))
                .and_then(|e| e.as_array())
                .map(|arr| {
                    arr.iter()
                        .filter_map(|v| v.as_str().map(|s| s.to_string()))
                        .collect()
                });

            out.push(ModelCatalogItem {
                id: id.to_string(),
                display_name: display,
                recommended_api,
                api_base_url,
                thinking_hint: infer_thinking_hint_for_model(
                    id,
                    reasoning_meta,
                    supported_efforts.as_deref(),
                ),
            });
        }
    }
}

#[derive(Debug, Deserialize)]
struct RawTypoItem {
    #[serde(default)]
    wrong: String,
    #[serde(default)]
    suggestion: String,
    #[serde(default)]
    context: String,
    #[serde(default)]
    reason: String,
}

#[derive(Debug, Deserialize)]
struct RawTypoResponse {
    #[serde(default)]
    typos: Vec<RawTypoItem>,
}

#[derive(Debug, Deserialize)]
struct RawGrammarItem {
    #[serde(default)]
    original: String,
    #[serde(default)]
    suggestion: String,
    #[serde(default)]
    reason: String,
}

#[derive(Debug, Deserialize)]
struct RawGrammarResponse {
    #[serde(default)]
    grammars: Vec<RawGrammarItem>,
}

#[derive(Debug, Deserialize)]
struct RawCombinedResponse {
    #[serde(default)]
    typos: Vec<RawTypoItem>,
    #[serde(default)]
    grammars: Vec<RawGrammarItem>,
}

fn style_instruction(style: DetectionStyle) -> &'static str {
    match style {
        DetectionStyle::Gentle => {
            "判定尺度【温和贴合写作】：\
            1. 尊重作者个人文风、人物口语对话、网文常见表达及合理简称；\
            2. 专有名词、人名（如陈锋、沈大王）、英文术语（如Java、byte、0.75f）、拟声词（如“呃……”）和标点风格不要误判；\
            3. 只报出确凿无疑的错别字或明显不通顺、有语法缺陷的病句，切勿吹毛求疵。"
        }
        DetectionStyle::Strict => {
            "判定尺度【严格按书面规范】：\
            1. 严格依据现代汉语规范用字与标准书面语法进行排查；\
            2. 包含“的/地/得”误用、搭配不当、成分残缺、语序不当、句式杂糅、重复啰嗦、指代不明等均需指出；\
            3. 专有名词与明确代码片段除外。"
        }
    }
}

fn typo_system_prompt(style: DetectionStyle) -> String {
    format!(
        "你是一位高效精准的中文文字编辑，当前任务【只检查错别字】（错字、别字、同音字误用、形近字误用、常见固定词写错）。\n\
        注意：不要改写正常句子结构或文风润色（病句问题由另一项检查负责）。\n{}\n\
        只返回严格的 JSON 对象，不要包含多余废话。格式：\n\
        {{\"typos\":[{{\"wrong\":\"错字或错误词\",\"suggestion\":\"正确字或正确词\",\"context\":\"包含该错字的原文短片段(8~20字，一字不差源自原文)\",\"reason\":\"简短原因(12字以内)\"}}]}}\n\
        如果没有错别字，直接返回 {{\"typos\":[]}}。wrong 和 context 必须一字不差源自原文。",
        style_instruction(style)
    )
}

fn grammar_system_prompt(style: DetectionStyle) -> String {
    format!(
        "你是一位资深中文文字编辑，负责精准检测文章中的【病句】（成分残缺、搭配不当、语序不当、句式杂糅、表意重复、前后矛盾、明显漏字导致句子断裂等）。\n{}\n\
        只返回严格的 JSON 对象，不要包含多余废话。格式如下：\n\
        {{\"grammars\":[{{\"original\":\"存在语病的完整原句(必须一字不差源自原文)\",\"suggestion\":\"修改通顺后的完整句子(尽量保留原意与语气)\",\"reason\":\"简短病因说明(20字以内)\"}}]}}\n\
        注意：\n\
        - 如果没有病句，返回 {{\"grammars\":[]}}\n\
        - original 必须一字不差地复制原文句子；如果原句只有个别错别字但句子本身通顺，不要列为病句。",
        style_instruction(style)
    )
}

fn combined_system_prompt(style: DetectionStyle) -> String {
    format!(
        "你是一位资深中文文字编辑，负责同时精准检测文章中的【错别字】和【病句】。\n{}\n\
        只返回严格的 JSON 对象，不要包含多余废话。格式如下：\n\
        {{\"typos\":[{{\"wrong\":\"错字或错误词\",\"suggestion\":\"正确字或词\",\"context\":\"包含该错字的原文短片段(8~20字，一字不差源自原文)\",\"reason\":\"简短原因\"}}],\
        \"grammars\":[{{\"original\":\"存在语病的完整原句(一字不差源自原文)\",\"suggestion\":\"修改通顺后的完整句子\",\"reason\":\"简短病因\"}}]}}\n\
        注意：\n\
        - 没有问题对应数组返回 []；\n\
        - wrong、context、original 必须一字不差地来自原文。",
        style_instruction(style)
    )
}

pub async fn run_typo_check(
    settings: &AppSettings,
    chapter_id: &str,
    content: &str,
) -> Result<Vec<TypoIssue>, String> {
    if content.trim().is_empty() {
        return Ok(Vec::new());
    }
    let chunk_limit = settings.max_chunk_chars.clamp(500, 30000);
    let chunks = chunk_text_by_paragraphs(content, chunk_limit);
    let mut all_typos = Vec::new();
    let mut seen_spans: HashSet<(usize, usize)> = HashSet::new();

    for (chunk_char_start, chunk_text) in chunks {
        if chunk_text.trim().is_empty() {
            continue;
        }
        let sys = typo_system_prompt(settings.detection_style);
        let user_msg = format!("请检查下面这段文本中的错别字：\n\n{}", chunk_text);
        let raw_json = call_active_llm(settings, chapter_id, &sys, &user_msg).await?;
        let parsed: RawTypoResponse = parse_json_payload(&raw_json)?;
        let chunk_chars = chunk_text.chars().count();

        for item in parsed.typos {
            let wrong = item.wrong.trim();
            let sugg = item.suggestion.trim();
            if wrong.is_empty() || sugg.is_empty() || wrong == sugg {
                continue;
            }
            if let Some((start, end)) =
                locate_char_span(content, wrong, Some(&item.context), chunk_char_start, chunk_chars)
            {
                if seen_spans.insert((start, end)) {
                    all_typos.push(TypoIssue {
                        id: uuid::Uuid::new_v4().to_string(),
                        wrong: wrong.to_string(),
                        suggestion: sugg.to_string(),
                        context: item.context.trim().to_string(),
                        reason: item.reason.trim().to_string(),
                        start,
                        end,
                        ignored: false,
                    });
                }
            }
        }
    }

    all_typos.sort_by_key(|t| t.start);
    Ok(all_typos)
}

pub async fn run_grammar_check(
    settings: &AppSettings,
    chapter_id: &str,
    content: &str,
) -> Result<Vec<GrammarIssue>, String> {
    if content.trim().is_empty() {
        return Ok(Vec::new());
    }
    let chunk_limit = settings.max_chunk_chars.clamp(500, 30000);
    let chunks = chunk_text_by_paragraphs(content, chunk_limit);
    let mut all_grammars = Vec::new();
    let mut seen_spans: HashSet<(usize, usize)> = HashSet::new();

    for (chunk_char_start, chunk_text) in chunks {
        if chunk_text.trim().is_empty() {
            continue;
        }
        let sys = grammar_system_prompt(settings.detection_style);
        let user_msg = format!("请检查下面这段文本中的病句：\n\n{}", chunk_text);
        let raw_json = call_active_llm(settings, chapter_id, &sys, &user_msg).await?;
        let parsed: RawGrammarResponse = parse_json_payload(&raw_json)?;
        let chunk_chars = chunk_text.chars().count();

        for item in parsed.grammars {
            let orig = item.original.trim();
            let sugg = item.suggestion.trim();
            if orig.is_empty() || sugg.is_empty() || orig == sugg {
                continue;
            }
            if let Some((start, end)) =
                locate_char_span(content, orig, None, chunk_char_start, chunk_chars)
            {
                if seen_spans.insert((start, end)) {
                    all_grammars.push(GrammarIssue {
                        id: uuid::Uuid::new_v4().to_string(),
                        original: orig.to_string(),
                        suggestion: sugg.to_string(),
                        reason: item.reason.trim().to_string(),
                        start,
                        end,
                        ignored: false,
                    });
                }
            }
        }
    }

    all_grammars.sort_by_key(|g| g.start);
    Ok(all_grammars)
}

pub async fn run_both_checks(
    settings: &AppSettings,
    chapter_id: &str,
    content: &str,
) -> Result<(Vec<TypoIssue>, Vec<GrammarIssue>), String> {
    if content.trim().is_empty() {
        return Ok((Vec::new(), Vec::new()));
    }
    let chunk_limit = settings.max_chunk_chars.clamp(500, 30000);
    let chunks = chunk_text_by_paragraphs(content, chunk_limit);
    let mut all_typos = Vec::new();
    let mut all_grammars = Vec::new();
    let mut seen_typos: HashSet<(usize, usize)> = HashSet::new();
    let mut seen_grammars: HashSet<(usize, usize)> = HashSet::new();

    for (chunk_char_start, chunk_text) in chunks {
        if chunk_text.trim().is_empty() {
            continue;
        }
        let sys = combined_system_prompt(settings.detection_style);
        let user_msg = format!("请同时检查下面这段文本中的错别字与病句：\n\n{}", chunk_text);
        let raw_json = call_active_llm(settings, chapter_id, &sys, &user_msg).await?;
        let parsed: RawCombinedResponse = parse_json_payload(&raw_json)?;
        let chunk_chars = chunk_text.chars().count();

        for item in parsed.typos {
            let wrong = item.wrong.trim();
            let sugg = item.suggestion.trim();
            if wrong.is_empty() || sugg.is_empty() || wrong == sugg {
                continue;
            }
            if let Some((start, end)) =
                locate_char_span(content, wrong, Some(&item.context), chunk_char_start, chunk_chars)
            {
                if seen_typos.insert((start, end)) {
                    all_typos.push(TypoIssue {
                        id: uuid::Uuid::new_v4().to_string(),
                        wrong: wrong.to_string(),
                        suggestion: sugg.to_string(),
                        context: item.context.trim().to_string(),
                        reason: item.reason.trim().to_string(),
                        start,
                        end,
                        ignored: false,
                    });
                }
            }
        }

        for item in parsed.grammars {
            let orig = item.original.trim();
            let sugg = item.suggestion.trim();
            if orig.is_empty() || sugg.is_empty() || orig == sugg {
                continue;
            }
            if let Some((start, end)) =
                locate_char_span(content, orig, None, chunk_char_start, chunk_chars)
            {
                if seen_grammars.insert((start, end)) {
                    all_grammars.push(GrammarIssue {
                        id: uuid::Uuid::new_v4().to_string(),
                        original: orig.to_string(),
                        suggestion: sugg.to_string(),
                        reason: item.reason.trim().to_string(),
                        start,
                        end,
                        ignored: false,
                    });
                }
            }
        }
    }

    all_typos.sort_by_key(|t| t.start);
    all_grammars.sort_by_key(|g| g.start);
    Ok((all_typos, all_grammars))
}

async fn call_active_llm(
    settings: &AppSettings,
    chapter_id: &str,
    system_prompt: &str,
    user_prompt: &str,
) -> Result<String, String> {
    let (profile, is_go) = active_profile(settings);
    let api_key = profile.api_key.trim();
    let model = profile.model.trim();

    if api_key.is_empty() {
        return Err(if is_go {
            "请先在右上角“设置”中填入 OpenCode Go 的 API Key".to_string()
        } else {
            "请先在右上角“设置”中填入自定义接口的 API Key".to_string()
        });
    }
    if model.is_empty() {
        return Err("请先在右上角“设置”中选择或填写模型名称".to_string());
    }

    let cached_meta = profile.available_models.iter().find(|m| m.id == model);
    let cached_api = cached_meta.map(|m| m.recommended_api.as_str()).filter(|s| !s.is_empty());

    let effective_level = resolve_effective_thinking_level(
        &profile.thinking_level,
        cached_meta.map(|m| m.thinking_hint.available_levels.as_slice()),
    );

    let base_url = if is_go {
        if let Some(meta) = cached_meta {
            if !meta.api_base_url.trim().is_empty() {
                meta.api_base_url.trim().trim_end_matches('/').to_string()
            } else {
                OPENCODE_GO_BASE_URL.to_string()
            }
        } else {
            OPENCODE_GO_BASE_URL.to_string()
        }
    } else {
        normalize_base_url(&profile.base_url)?
    };

    let session_header = if is_go {
        let cid = chapter_id.trim();
        Some(if cid.is_empty() {
            "proofreader-default".to_string()
        } else {
            format!("proofreader-{}", cid)
        })
    } else {
        None
    };

    let client = build_http_client()?;

    if is_go && cached_api == Some("responses") {
        return call_openai_responses(
            &client,
            &base_url,
            api_key,
            model,
            &effective_level,
            session_header.as_deref(),
            system_prompt,
            user_prompt,
        )
        .await;
    }

    let use_anthropic = is_go && is_opencode_anthropic_model(model, cached_api);

    if use_anthropic {
        match call_anthropic_messages(
            &client,
            &base_url,
            api_key,
            model,
            &effective_level,
            session_header.as_deref(),
            system_prompt,
            user_prompt,
        )
        .await
        {
            Ok(txt) => return Ok(txt),
            Err(err) if err.contains("404") || err.contains("chat/completions") => {
                return call_openai_chat(
                    &client,
                    OPENCODE_GO_BASE_URL,
                    api_key,
                    model,
                    &effective_level,
                    session_header.as_deref(),
                    system_prompt,
                    user_prompt,
                )
                .await;
            }
            Err(err) => return Err(err),
        }
    }

    match call_openai_chat(
        &client,
        &base_url,
        api_key,
        model,
        &effective_level,
        session_header.as_deref(),
        system_prompt,
        user_prompt,
    )
    .await
    {
        Ok(txt) => Ok(txt),
        Err(err) if is_go && (err.contains("messages") || err.contains("404")) => {
            call_anthropic_messages(
                &client,
                &base_url,
                api_key,
                model,
                &effective_level,
                session_header.as_deref(),
                system_prompt,
                user_prompt,
            )
            .await
        }
        Err(err) => Err(err),
    }
}

fn resolve_effective_thinking_level(
    selected: &str,
    supported_levels: Option<&[String]>,
) -> String {
    let s = selected.trim().to_ascii_lowercase();
    let Some(levels) = supported_levels else {
        return s;
    };
    if s == "auto" || levels.is_empty() || levels.iter().any(|l| l == &s) {
        return s;
    }
    // Snap gracefully to nearest supported effort when model only offers subset (e.g. ["auto","low","high","max"])
    if s == "medium" {
        if levels.iter().any(|l| l == "low") {
            return "low".to_string();
        }
        if levels.iter().any(|l| l == "high") {
            return "high".to_string();
        }
    }
    if s == "xhigh" && levels.iter().any(|l| l == "max") {
        return "max".to_string();
    }
    if s == "max" && levels.iter().any(|l| l == "high") {
        return "high".to_string();
    }
    "auto".to_string()
}

async fn call_openai_chat(
    client: &reqwest::Client,
    base_url: &str,
    api_key: &str,
    model: &str,
    thinking_level: &str,
    session_id: Option<&str>,
    system_prompt: &str,
    user_prompt: &str,
) -> Result<String, String> {
    let url = format!("{}/chat/completions", base_url.trim_end_matches('/'));
    let effort = map_thinking_level_openai(thinking_level);

    let mut payload = json!({
        "model": model,
        "messages": [
            { "role": "system", "content": system_prompt },
            { "role": "user", "content": user_prompt }
        ],
        "temperature": 0.1
    });

    if let Some(ref lvl) = effort {
        payload
            .as_object_mut()
            .unwrap()
            .insert("reasoning_effort".to_string(), json!(lvl));
    }

    let send_req = |body: &Value| {
        let mut req = client.post(&url).bearer_auth(api_key).json(body);
        if let Some(sid) = session_id {
            req = req.header("x-opencode-session", sid);
        }
        req.send()
    };

    let mut resp = match send_req(&payload).await {
        Ok(r) => r,
        Err(first_err) => {
            tokio::time::sleep(Duration::from_millis(400)).await;
            send_req(&payload).await.map_err(|e| {
                format!(
                    "{} (首次错误: {})",
                    format_reqwest_error("网络请求失败", &e),
                    first_err
                )
            })?
        }
    };

    let mut status = resp.status();
    let mut text = resp
        .text()
        .await
        .map_err(|e| format_reqwest_error("读取接口响应失败", &e))?;

    if status.as_u16() == 400 && effort.is_some() {
        let lower_err = text.to_ascii_lowercase();
        if lower_err.contains("reasoning")
            || lower_err.contains("thinking")
            || lower_err.contains("effort")
            || lower_err.contains("unknown")
            || lower_err.contains("unsupported")
        {
            let mut retry_payload = payload.clone();
            if let Some(obj) = retry_payload.as_object_mut() {
                obj.remove("reasoning_effort");
                if lower_err.contains("temperature") {
                    obj.remove("temperature");
                }
            }
            resp = send_req(&retry_payload)
                .await
                .map_err(|e| format_reqwest_error("网络重试失败", &e))?;
            status = resp.status();
            text = resp
                .text()
                .await
                .map_err(|e| format_reqwest_error("读取接口响应失败", &e))?;
        }
    }

    if !status.is_success() {
        return Err(format!(
            "检测请求失败（HTTP {}）：{}",
            status.as_u16(),
            truncate_err(&text, 280)
        ));
    }

    let v: Value = serde_json::from_str(&text)
        .map_err(|e| format!("解析模型返回 JSON 失败: {}", e))?;

    let content = v
        .get("choices")
        .and_then(|c| c.get(0))
        .and_then(|c| c.get("message"))
        .and_then(|m| m.get("content"))
        .and_then(|c| {
            if let Some(s) = c.as_str() {
                Some(s.to_string())
            } else if let Some(arr) = c.as_array() {
                let joined: String = arr
                    .iter()
                    .filter_map(|part| part.get("text").and_then(|t| t.as_str()))
                    .collect::<Vec<_>>()
                    .join("\n");
                Some(joined)
            } else {
                None
            }
        })
        .ok_or_else(|| format!("接口返回中未找到回复内容: {}", truncate_err(&text, 200)))?;

    Ok(content)
}

async fn call_openai_responses(
    client: &reqwest::Client,
    base_url: &str,
    api_key: &str,
    model: &str,
    thinking_level: &str,
    session_id: Option<&str>,
    system_prompt: &str,
    user_prompt: &str,
) -> Result<String, String> {
    let url = format!("{}/responses", base_url.trim_end_matches('/'));
    let effort = map_thinking_level_openai(thinking_level);

    let mut payload = json!({
        "model": model,
        "instructions": system_prompt,
        "input": user_prompt
    });

    if let Some(ref lvl) = effort {
        payload
            .as_object_mut()
            .unwrap()
            .insert("reasoning".to_string(), json!({ "effort": lvl }));
    }

    let mut req = client.post(&url).bearer_auth(api_key).json(&payload);
    if let Some(sid) = session_id {
        req = req.header("x-opencode-session", sid);
    }

    let resp = match req.send().await {
        Ok(r) => r,
        Err(first_err) => {
            tokio::time::sleep(Duration::from_millis(400)).await;
            let mut retry_req = client.post(&url).bearer_auth(api_key).json(&payload);
            if let Some(sid) = session_id {
                retry_req = retry_req.header("x-opencode-session", sid);
            }
            retry_req.send().await.map_err(|e| {
                format!(
                    "{} (首次错误: {})",
                    format_reqwest_error("网络请求失败", &e),
                    first_err
                )
            })?
        }
    };

    let status = resp.status();
    let text = resp
        .text()
        .await
        .map_err(|e| format!("读取接口响应失败: {}", e))?;

    if !status.is_success() {
        return Err(format!(
            "检测请求失败（HTTP {}）：{}",
            status.as_u16(),
            truncate_err(&text, 280)
        ));
    }

    let v: Value = serde_json::from_str(&text)
        .map_err(|e| format!("解析模型返回 JSON 失败: {}", e))?;

    if let Some(out_text) = v.get("output_text").and_then(|x| x.as_str()) {
        if !out_text.trim().is_empty() {
            return Ok(out_text.to_string());
        }
    }

    if let Some(arr) = v.get("output").and_then(|o| o.as_array()) {
        let mut texts = Vec::new();
        for item in arr {
            if let Some(parts) = item.get("content").and_then(|c| c.as_array()) {
                for p in parts {
                    if let Some(t) = p.get("text").and_then(|x| x.as_str()) {
                        texts.push(t.to_string());
                    }
                }
            }
        }
        if !texts.is_empty() {
            return Ok(texts.join("\n"));
        }
    }

    Err(format!("接口返回中未找到文本内容: {}", truncate_err(&text, 200)))
}

async fn call_anthropic_messages(
    client: &reqwest::Client,
    base_url: &str,
    api_key: &str,
    model: &str,
    thinking_level: &str,
    session_id: Option<&str>,
    system_prompt: &str,
    user_prompt: &str,
) -> Result<String, String> {
    let url = format!("{}/messages", base_url.trim_end_matches('/'));
    let budget = map_thinking_budget_anthropic(thinking_level);

    let mut payload = json!({
        "model": model,
        "max_tokens": budget.map(|b| b + 4096).unwrap_or(4096),
        "system": system_prompt,
        "messages": [
            { "role": "user", "content": user_prompt }
        ]
    });

    if let Some(b) = budget {
        payload.as_object_mut().unwrap().insert(
            "thinking".to_string(),
            json!({ "type": "enabled", "budget_tokens": b }),
        );
    } else {
        payload
            .as_object_mut()
            .unwrap()
            .insert("temperature".to_string(), json!(0.1));
    }

    let send_req = |body: &Value| {
        let mut req = client
            .post(&url)
            .header("x-api-key", api_key)
            .header("anthropic-version", "2023-06-01")
            .bearer_auth(api_key)
            .json(body);
        if let Some(sid) = session_id {
            req = req.header("x-opencode-session", sid);
        }
        req.send()
    };

    let mut resp = match send_req(&payload).await {
        Ok(r) => r,
        Err(first_err) => {
            tokio::time::sleep(Duration::from_millis(400)).await;
            send_req(&payload).await.map_err(|e| {
                format!(
                    "{} (首次错误: {})",
                    format_reqwest_error("网络请求失败", &e),
                    first_err
                )
            })?
        }
    };

    let mut status = resp.status();
    let mut text = resp
        .text()
        .await
        .map_err(|e| format_reqwest_error("读取接口响应失败", &e))?;

    if status.as_u16() == 400 && budget.is_some() {
        let retry_payload = json!({
            "model": model,
            "max_tokens": 4096,
            "system": system_prompt,
            "messages": [
                { "role": "user", "content": user_prompt }
            ],
            "temperature": 0.1
        });
        resp = send_req(&retry_payload)
            .await
            .map_err(|e| format_reqwest_error("网络重试失败", &e))?;
        status = resp.status();
        text = resp
            .text()
            .await
            .map_err(|e| format_reqwest_error("读取接口响应失败", &e))?;
    }

    if !status.is_success() {
        return Err(format!(
            "检测请求失败（HTTP {}）：{}",
            status.as_u16(),
            truncate_err(&text, 280)
        ));
    }

    let v: Value = serde_json::from_str(&text)
        .map_err(|e| format!("解析模型返回 JSON 失败: {}", e))?;

    let content = v
        .get("content")
        .and_then(|c| c.as_array())
        .map(|arr| {
            arr.iter()
                .filter(|b| b.get("type").and_then(|t| t.as_str()) == Some("text"))
                .filter_map(|b| b.get("text").and_then(|t| t.as_str()))
                .collect::<Vec<_>>()
                .join("\n")
        })
        .filter(|s| !s.is_empty())
        .ok_or_else(|| format!("接口返回中未找到文本内容: {}", truncate_err(&text, 200)))?;

    Ok(content)
}

fn map_thinking_level_openai(level: &str) -> Option<String> {
    match level.trim().to_ascii_lowercase().as_str() {
        "minimal" => Some("minimal".to_string()),
        "low" => Some("low".to_string()),
        "medium" => Some("medium".to_string()),
        "high" => Some("high".to_string()),
        "xhigh" => Some("xhigh".to_string()),
        "max" => Some("max".to_string()),
        _ => None, // "auto" or "off" -> omit reasoning_effort
    }
}

fn map_thinking_budget_anthropic(level: &str) -> Option<u32> {
    match level.trim().to_ascii_lowercase().as_str() {
        "minimal" => Some(1024),
        "low" => Some(2048),
        "medium" => Some(6000),
        "high" => Some(12000),
        "xhigh" | "max" => Some(20000),
        _ => None,
    }
}

/// Strip `<think>...</think>` blocks and markdown code fences, then extract JSON object.
pub fn parse_json_payload<T: for<'de> Deserialize<'de>>(raw: &str) -> Result<T, String> {
    let mut cleaned = raw.trim().to_string();

    while let Some(start) = cleaned.find("<think>") {
        if let Some(end) = cleaned[start..].find("</think>") {
            cleaned.replace_range(start..start + end + "</think>".len(), "");
        } else {
            break;
        }
    }

    cleaned = cleaned.trim().to_string();
    if let Some(stripped) = cleaned.strip_prefix("```json") {
        cleaned = stripped.trim().to_string();
    } else if let Some(stripped) = cleaned.strip_prefix("```") {
        cleaned = stripped.trim().to_string();
    }
    if let Some(stripped) = cleaned.strip_suffix("```") {
        cleaned = stripped.trim().to_string();
    }

    if let (Some(obj_start), Some(obj_end)) = (cleaned.find('{'), cleaned.rfind('}')) {
        if obj_end >= obj_start {
            let slice = &cleaned[obj_start..=obj_end];
            if let Ok(parsed) = serde_json::from_str::<T>(slice) {
                return Ok(parsed);
            }
        }
    }

    serde_json::from_str::<T>(&cleaned)
        .map_err(|e| format!("模型输出格式非有效 JSON（{}）: {}", e, truncate_err(&cleaned, 180)))
}

fn truncate_err(s: &str, max_chars: usize) -> String {
    let chars: Vec<char> = s.chars().collect();
    if chars.len() <= max_chars {
        s.to_string()
    } else {
        let head: String = chars[..max_chars].iter().collect();
        format!("{}...", head)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_normalize_base_url() {
        assert_eq!(
            normalize_base_url("https://api.deepseek.com").unwrap(),
            "https://api.deepseek.com/v1"
        );
        assert_eq!(
            normalize_base_url("https://api.openai.com/v1/chat/completions").unwrap(),
            "https://api.openai.com/v1"
        );
        assert_eq!(
            normalize_base_url("https://open.bigmodel.cn/api/paas/v4/").unwrap(),
            "https://open.bigmodel.cn/api/paas/v4"
        );
    }

    #[test]
    fn test_parse_json_with_think_and_fences() {
        let sample = "<think>let me inspect...</think>\n```json\n{\"typos\":[{\"wrong\":\"智\",\"suggestion\":\"知\",\"context\":\"智乎上\",\"reason\":\"错别字\"}]}\n```";
        let parsed: RawTypoResponse = parse_json_payload(sample).unwrap();
        assert_eq!(parsed.typos.len(), 1);
        assert_eq!(parsed.typos[0].wrong, "智");
        assert_eq!(parsed.typos[0].suggestion, "知");
    }

    #[test]
    fn test_thinking_hints_inference() {
        let ds = infer_thinking_hint_for_model("deepseek-v4-pro", None, None);
        assert!(ds.supports_thinking);
        assert_eq!(ds.recommended_level, "low");

        let gpt4o = infer_thinking_hint_for_model("gpt-4o-mini", None, None);
        assert!(!gpt4o.supports_thinking);
        assert_eq!(gpt4o.recommended_level, "off");

        let explicit = infer_thinking_hint_for_model(
            "deepseek-v4.1-flash",
            Some(true),
            Some(&["low".to_string(), "high".to_string(), "max".to_string()]),
        );
        assert_eq!(explicit.recommended_level, "low");
        assert!(explicit.available_levels.contains(&"max".to_string()));
    }

    #[test]
    fn test_settings_default_and_legacy_max_chunk_chars() {
        let def = AppSettings::default();
        assert_eq!(def.max_chunk_chars, 4500);
        assert_eq!(def.batch_concurrency, 3);
        assert_eq!(
            def.batch_check_mode,
            crate::models::BatchCheckMode::BothConcurrent
        );

        let legacy_json = r#"{"font_size":18}"#;
        let parsed: AppSettings = serde_json::from_str(legacy_json).unwrap();
        assert_eq!(parsed.max_chunk_chars, 4500);
        assert_eq!(parsed.batch_concurrency, 3);
        assert_eq!(
            parsed.batch_check_mode,
            crate::models::BatchCheckMode::BothConcurrent
        );
        assert_eq!(parsed.font_size, 18);
    }

    #[tokio::test]
    #[ignore]
    async fn test_live_opencode_go_check() {
        let key = std::env::var("OPENCODE_TEST_KEY").expect("OPENCODE_TEST_KEY");
        let models = fetch_models(true, "", &key).await.expect("fetch_models");
        assert!(!models.is_empty());

        let mut settings = AppSettings::default();
        settings.opencode_go.api_key = key;
        settings.opencode_go.model = "deepseek-v4.1-flash".to_string();
        settings.opencode_go.available_models = models;
        settings.opencode_go.thinking_level = "low".to_string();
        let sample = "正在食堂吃饭的陈锋，觉得有些基情四射。\n\n他拿出手机，在智乎上看到一篇文章。\n\n为了显示出身为学长的见识，也为了显示出沈大王工作室的水平，他第二个问题就不再提问基础知识，而是提问比较难，且一口气难倒陈锋。";
        let res = run_both_checks(&settings, "test-chap-1", sample).await;
        println!("LIVE RES: {:?}", res);
        assert!(res.is_ok(), "live check failed: {:?}", res);
    }
}
