use crate::models::FormatStyle;
use regex::Regex;
use std::sync::OnceLock;

/// Count non-whitespace characters, matching standard Chinese writing/editor word counts.
pub fn count_words(text: &str) -> usize {
    text.chars().filter(|c| !c.is_whitespace()).count()
}

/// Normalize and format article paragraphs according to the selected formatting style.
pub fn format_text(text: &str, style: FormatStyle) -> String {
    let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
    let paragraphs: Vec<String> = normalized
        .lines()
        .map(|line| line.trim_matches(|c: char| c.is_whitespace() || c == '\u{3000}'))
        .filter(|line| !line.is_empty())
        .map(|line| match style {
            FormatStyle::WebNovel => line.to_string(),
            FormatStyle::Traditional => format!("　　{}", line),
        })
        .collect();

    match style {
        FormatStyle::WebNovel => paragraphs.join("\n\n"),
        FormatStyle::Traditional => paragraphs.join("\n"),
    }
}

fn chapter_heading_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r"^(?i)(?:第\s*[零一二三四五六七八九十百千万两〇0-9]+\s*[章卷节回集部话篇](?:[\s：:　\-—·\.].*)?|(?:序章|序幕|楔子|引子|前言|后记|尾声|终章|番外(?:\s*[零一二三四五六七八九十百千万0-9一-龥]*)?)(?:[\s：:　\-—].*)?|Chapter\s+[0-9IVXivx]+(?:[\s：:.\-—].*)?)$",
        )
        .expect("valid chapter regex")
    })
}

/// Detect whether raw text contains multiple chapters and split them cleanly.
/// Returns a list of `(title, content)` pairs.
pub fn split_chapters(raw: &str, fallback_title: &str) -> Vec<(String, String)> {
    let normalized = raw.replace("\r\n", "\n").replace('\r', "\n");
    let re = chapter_heading_regex();

    let mut heading_lines: Vec<(usize, String)> = Vec::new();
    let lines: Vec<&str> = normalized.lines().collect();

    for (idx, line) in lines.iter().enumerate() {
        let trimmed = line.trim_matches(|c: char| c.is_whitespace() || c == '\u{3000}');
        // Guard against matching overly long narrative sentences that happen to start with 第X章
        if !trimmed.is_empty() && trimmed.chars().count() <= 45 && re.is_match(trimmed) {
            heading_lines.push((idx, trimmed.to_string()));
        }
    }

    if heading_lines.len() < 2 {
        // Single chapter or plain article
        if let Some((first_idx, title)) = heading_lines.first() {
            // If heading is near the top, use it as chapter title and keep content after it (or full text if nothing before)
            let before = lines[..*first_idx].join("\n").trim().to_string();
            if before.is_empty() {
                let body = lines[*first_idx + 1..].join("\n").trim().to_string();
                let final_body = if body.is_empty() {
                    normalized.trim().to_string()
                } else {
                    body
                };
                return vec![(title.clone(), final_body)];
            }
        }
        return vec![(fallback_title.to_string(), normalized.trim().to_string())];
    }

    let mut chapters: Vec<(String, String)> = Vec::new();

    // Include any meaningful preface before the first chapter heading
    let first_idx = heading_lines[0].0;
    let preface = lines[..first_idx].join("\n").trim().to_string();
    if !preface.is_empty() && count_words(&preface) >= 5 {
        chapters.push(("序言 / 开头".to_string(), preface));
    }

    for i in 0..heading_lines.len() {
        let (start_line, ref title) = heading_lines[i];
        let end_line = if i + 1 < heading_lines.len() {
            heading_lines[i + 1].0
        } else {
            lines.len()
        };
        let body = lines[start_line + 1..end_line].join("\n").trim().to_string();
        // Skip empty volume divider headings like "第一卷" immediately followed by "第一章"
        if body.is_empty() && (title.contains('卷') || title.contains('部')) {
            continue;
        }
        chapters.push((title.clone(), body));
    }

    chapters
}

/// Chunk long text cleanly along paragraph boundaries without exceeding `max_chars`.
pub fn chunk_text_by_paragraphs(text: &str, max_chars: usize) -> Vec<(usize, String)> {
    let chars: Vec<char> = text.chars().collect();
    if chars.len() <= max_chars {
        return vec![(0, text.to_string())];
    }

    let mut chunks = Vec::new();
    let mut chunk_start_char = 0usize;
    let mut current = String::new();
    let mut current_chars = 0usize;

    let mut byte_offset = 0usize;
    let mut char_offset = 0usize;

    for segment in text.split_inclusive('\n') {
        let seg_chars = segment.chars().count();
        if current_chars > 0 && current_chars + seg_chars > max_chars {
            chunks.push((chunk_start_char, std::mem::take(&mut current)));
            chunk_start_char = char_offset;
            current_chars = 0;
        }
        if seg_chars > max_chars && current_chars == 0 {
            // Single huge paragraph fallback: split into bounded slices
            let mut local_start = 0usize;
            let seg_vec: Vec<char> = segment.chars().collect();
            while local_start < seg_vec.len() {
                let take = (local_start + max_chars).min(seg_vec.len());
                let slice: String = seg_vec[local_start..take].iter().collect();
                chunks.push((char_offset + local_start, slice));
                local_start = take;
            }
            chunk_start_char = char_offset + seg_chars;
        } else {
            current.push_str(segment);
            current_chars += seg_chars;
        }
        byte_offset += segment.len();
        char_offset += seg_chars;
    }

    let _ = byte_offset;
    if !current.is_empty() {
        chunks.push((chunk_start_char, current));
    }

    chunks
}

/// Locate a snippet inside `text` starting near `hint_start_char` (or searching the chunk range).
/// Returns `(start_char, end_char)` in character indices.
pub fn locate_char_span(
    text: &str,
    snippet: &str,
    context: Option<&str>,
    chunk_char_start: usize,
    chunk_char_len: usize,
) -> Option<(usize, usize)> {
    if snippet.is_empty() {
        return None;
    }

    let chars: Vec<char> = text.chars().collect();
    let chunk_end = (chunk_char_start + chunk_char_len).min(chars.len());
    let chunk_slice: String = chars[chunk_char_start..chunk_end].iter().collect();

    // First try locating via context if provided
    if let Some(ctx) = context {
        let ctx_trimmed = ctx.trim();
        if !ctx_trimmed.is_empty() {
            if let Some(ctx_byte) = chunk_slice.find(ctx_trimmed) {
                if let Some(sub_byte) = ctx_trimmed.find(snippet) {
                    let abs_byte_in_chunk = ctx_byte + sub_byte;
                    let start_in_chunk = chunk_slice[..abs_byte_in_chunk].chars().count();
                    let snip_chars = snippet.chars().count();
                    let start = chunk_char_start + start_in_chunk;
                    return Some((start, start + snip_chars));
                }
            }
        }
    }

    // Try finding inside the chunk directly
    if let Some(byte_pos) = chunk_slice.find(snippet) {
        let start_in_chunk = chunk_slice[..byte_pos].chars().count();
        let snip_chars = snippet.chars().count();
        let start = chunk_char_start + start_in_chunk;
        return Some((start, start + snip_chars));
    }

    // Fallback: search whole text
    if let Some(byte_pos) = text.find(snippet) {
        let start = text[..byte_pos].chars().count();
        let snip_chars = snippet.chars().count();
        return Some((start, start + snip_chars));
    }

    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_format_styles() {
        let sample = "　　第一段话。  \n\n   第二段话。\r\n";
        assert_eq!(format_text(sample, FormatStyle::WebNovel), "第一段话。\n\n第二段话。");
        assert_eq!(format_text(sample, FormatStyle::Traditional), "　　第一段话。\n　　第二段话。");
    }

    #[test]
    fn test_split_multiple_chapters() {
        let raw = "第一章 奇怪的男人\n正文一。\n第二章 工作室招人\n正文二。\n第三章 面试\n正文三。";
        let chapters = split_chapters(raw, "默认");
        assert_eq!(chapters.len(), 3);
        assert_eq!(chapters[0].0, "第一章 奇怪的男人");
        assert_eq!(chapters[0].1, "正文一。");
        assert_eq!(chapters[2].0, "第三章 面试");
        assert_eq!(chapters[2].1, "正文三。");
    }

    #[test]
    fn test_split_single_article() {
        let raw = "这是一篇普通的文章，没有章节标题。\n第二段内容。";
        let chapters = split_chapters(raw, "正文");
        assert_eq!(chapters.len(), 1);
        assert_eq!(chapters[0].0, "正文");
        assert!(chapters[0].1.contains("第二段内容"));
    }

    #[test]
    fn test_locate_span_with_context() {
        let full = "知乎是一个网站，智乎是一个错字。";
        let span = locate_char_span(full, "智", Some("智乎是一个错字"), 0, full.chars().count());
        assert_eq!(span, Some((8, 9)));
    }

    #[test]
    fn test_chunk_text_preserves_char_offsets() {
        let p1 = "第一段。".repeat(20); // 80 chars
        let p2 = "第二段。".repeat(20); // 80 chars
        let text = format!("{}\n{}", p1, p2);
        let chunks = chunk_text_by_paragraphs(&text, 100);
        assert_eq!(chunks.len(), 2);
        assert_eq!(chunks[0].0, 0);
        assert_eq!(chunks[1].0, p1.chars().count() + 1);
    }

    #[test]
    fn test_split_chapters_with_preface_and_english() {
        let raw = "这是一段比较长的开篇序言文字内容，用来验证开头文字是否会保留。\nChapter 1 Start\nBody 1\n第2章 进阶\nBody 2";
        let chapters = split_chapters(raw, "默认");
        assert_eq!(chapters.len(), 3);
        assert_eq!(chapters[0].0, "序言 / 开头");
        assert_eq!(chapters[1].0, "Chapter 1 Start");
        assert_eq!(chapters[2].0, "第2章 进阶");
    }

    #[test]
    fn test_split_skips_empty_volume_divider() {
        let raw = "第一卷\n第一章 奇怪的目光\n正文一。\n第二章 工作室招人\n正文二。";
        let chapters = split_chapters(raw, "默认");
        assert_eq!(chapters.len(), 2);
        assert_eq!(chapters[0].0, "第一章 奇怪的目光");
        assert_eq!(chapters[1].0, "第二章 工作室招人");
    }
}
