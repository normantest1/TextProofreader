use encoding_rs::{GB18030, UTF_16BE, UTF_16LE, UTF_8};
use quick_xml::events::{BytesEnd, BytesStart, BytesText, Event};
use quick_xml::{Reader, Writer};
use std::fs::File;
use std::io::{Cursor, Read, Write};
use std::path::Path;
use zip::write::SimpleFileOptions;
use zip::{ZipArchive, ZipWriter};

/// Read a `.txt` file with automatic UTF-8 / UTF-16 BOM / GB18030 decoding.
pub fn read_txt_file(path: &Path) -> Result<String, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("读取 TXT 文件失败: {}", e))?;
    Ok(decode_text_bytes(&bytes))
}

pub fn decode_text_bytes(bytes: &[u8]) -> String {
    if bytes.starts_with(&[0xEF, 0xBB, 0xBF]) {
        return String::from_utf8_lossy(&bytes[3..]).into_owned();
    }
    if bytes.starts_with(&[0xFF, 0xFE]) {
        let (cow, _, _) = UTF_16LE.decode(&bytes[2..]);
        return cow.into_owned();
    }
    if bytes.starts_with(&[0xFE, 0xFF]) {
        let (cow, _, _) = UTF_16BE.decode(&bytes[2..]);
        return cow.into_owned();
    }
    if let Ok(utf8) = std::str::from_utf8(bytes) {
        return utf8.to_string();
    }
    let (cow, _, had_errors) = GB18030.decode(bytes);
    if !had_errors {
        return cow.into_owned();
    }
    let (cow_utf8, _, _) = UTF_8.decode(bytes);
    cow_utf8.into_owned()
}

/// Extract plain paragraphs from a `.docx` Word file using pure Rust ZIP + XML parsing.
pub fn read_docx_file(path: &Path) -> Result<String, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("读取 Word 文件失败: {}", e))?;
    read_docx_bytes(&bytes)
}

pub fn read_docx_bytes(bytes: &[u8]) -> Result<String, String> {
    let cursor = Cursor::new(bytes);
    let mut archive =
        ZipArchive::new(cursor).map_err(|e| format!("Word 文件格式损坏或不是有效的 .docx: {}", e))?;

    let mut doc_xml = String::new();
    {
        let mut file = archive
            .by_name("word/document.xml")
            .map_err(|_| "Word 文件中缺少 word/document.xml".to_string())?;
        file.read_to_string(&mut doc_xml)
            .map_err(|e| format!("读取 Word 内容失败: {}", e))?;
    }

    let mut reader = Reader::from_str(&doc_xml);
    reader.config_mut().trim_text(false);

    let mut paragraphs: Vec<String> = Vec::new();
    let mut current_para = String::new();
    let mut in_paragraph = false;
    let mut in_text = false;
    let mut buf = Vec::new();

    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(ref e)) => {
                let qname = e.name();
                let name = local_name(qname.as_ref());
                if name == b"p" {
                    in_paragraph = true;
                    current_para.clear();
                } else if in_paragraph && (name == b"t" || name == b"delText") {
                    if name == b"t" {
                        in_text = true;
                    }
                } else if in_paragraph && name == b"br" {
                    current_para.push('\n');
                } else if in_paragraph && name == b"tab" {
                    current_para.push('\t');
                }
            }
            Ok(Event::Empty(ref e)) => {
                let qname = e.name();
                let name = local_name(qname.as_ref());
                if in_paragraph && name == b"br" {
                    current_para.push('\n');
                } else if in_paragraph && name == b"tab" {
                    current_para.push('\t');
                } else if name == b"p" {
                    paragraphs.push(String::new());
                }
            }
            Ok(Event::Text(ref e)) => {
                if in_paragraph && in_text {
                    let txt = e
                        .unescape()
                        .map_err(|err| format!("解析 Word 文本转义失败: {}", err))?;
                    current_para.push_str(&txt);
                }
            }
            Ok(Event::End(ref e)) => {
                let qname = e.name();
                let name = local_name(qname.as_ref());
                if name == b"t" {
                    in_text = false;
                } else if name == b"p" && in_paragraph {
                    paragraphs.push(current_para.trim_end_matches('\r').to_string());
                    current_para.clear();
                    in_paragraph = false;
                }
            }
            Ok(Event::Eof) => break,
            Err(e) => return Err(format!("解析 Word XML 出错: {}", e)),
            _ => {}
        }
        buf.clear();
    }

    Ok(paragraphs.join("\n"))
}

fn local_name(raw: &[u8]) -> &[u8] {
    match raw.iter().rposition(|&b| b == b':') {
        Some(pos) => &raw[pos + 1..],
        None => raw,
    }
}

/// Write a `.txt` file using UTF-8 encoding.
pub fn write_txt_file(path: &Path, content: &str) -> Result<(), String> {
    std::fs::write(path, content.as_bytes()).map_err(|e| format!("保存 TXT 文件失败: {}", e))
}

/// Write sections `(Option<heading>, body)` into a clean valid `.docx` file.
pub fn write_docx_file(path: &Path, sections: &[(Option<String>, String)]) -> Result<(), String> {
    let bytes = build_docx_bytes(sections)?;
    let mut file = File::create(path).map_err(|e| format!("创建 Word 文件失败: {}", e))?;
    file.write_all(&bytes)
        .map_err(|e| format!("写入 Word 文件失败: {}", e))
}

pub fn build_docx_bytes(sections: &[(Option<String>, String)]) -> Result<Vec<u8>, String> {
    let mut buffer = Cursor::new(Vec::new());
    {
        let mut zip = ZipWriter::new(&mut buffer);
        let options = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);

        let content_types = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
  <Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
  <Default Extension="xml" ContentType="application/xml"/>
  <Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/>
</Types>"#;

        let rels = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/>
</Relationships>"#;

        let doc_rels = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"></Relationships>"#;

        let document_xml = build_document_xml(sections)?;

        zip.start_file("[Content_Types].xml", options)
            .map_err(|e| format!("构建 docx 失败: {}", e))?;
        zip.write_all(content_types.as_bytes())
            .map_err(|e| format!("写入 docx 失败: {}", e))?;

        zip.start_file("_rels/.rels", options)
            .map_err(|e| format!("构建 docx 失败: {}", e))?;
        zip.write_all(rels.as_bytes())
            .map_err(|e| format!("写入 docx 失败: {}", e))?;

        zip.start_file("word/_rels/document.xml.rels", options)
            .map_err(|e| format!("构建 docx 失败: {}", e))?;
        zip.write_all(doc_rels.as_bytes())
            .map_err(|e| format!("写入 docx 失败: {}", e))?;

        zip.start_file("word/document.xml", options)
            .map_err(|e| format!("构建 docx 失败: {}", e))?;
        zip.write_all(document_xml.as_bytes())
            .map_err(|e| format!("写入 docx 失败: {}", e))?;

        zip.finish().map_err(|e| format!("完成 docx 打包失败: {}", e))?;
    }
    Ok(buffer.into_inner())
}

fn build_document_xml(sections: &[(Option<String>, String)]) -> Result<String, String> {
    let mut writer = Writer::new(Vec::new());
    writer
        .write_event(Event::Decl(quick_xml::events::BytesDecl::new(
            "1.0",
            Some("UTF-8"),
            Some("yes"),
        )))
        .map_err(|e| e.to_string())?;

    let mut doc = BytesStart::new("w:document");
    doc.push_attribute((
        "xmlns:w",
        "http://schemas.openxmlformats.org/wordprocessingml/2006/main",
    ));
    writer.write_event(Event::Start(doc)).map_err(|e| e.to_string())?;
    writer
        .write_event(Event::Start(BytesStart::new("w:body")))
        .map_err(|e| e.to_string())?;

    for (idx, (heading, body)) in sections.iter().enumerate() {
        if let Some(title) = heading {
            if idx > 0 {
                write_paragraph(&mut writer, "", false)?;
            }
            write_paragraph(&mut writer, title, true)?;
        }
        let normalized = body.replace("\r\n", "\n").replace('\r', "\n");
        for line in normalized.split('\n') {
            write_paragraph(&mut writer, line, false)?;
        }
    }

    writer
        .write_event(Event::End(BytesEnd::new("w:body")))
        .map_err(|e| e.to_string())?;
    writer
        .write_event(Event::End(BytesEnd::new("w:document")))
        .map_err(|e| e.to_string())?;

    String::from_utf8(writer.into_inner()).map_err(|e| e.to_string())
}

fn write_paragraph(writer: &mut Writer<Vec<u8>>, text: &str, bold: bool) -> Result<(), String> {
    writer
        .write_event(Event::Start(BytesStart::new("w:p")))
        .map_err(|e| e.to_string())?;

    if !text.is_empty() {
        writer
            .write_event(Event::Start(BytesStart::new("w:r")))
            .map_err(|e| e.to_string())?;

        if bold {
            writer
                .write_event(Event::Start(BytesStart::new("w:rPr")))
                .map_err(|e| e.to_string())?;
            writer
                .write_event(Event::Empty(BytesStart::new("w:b")))
                .map_err(|e| e.to_string())?;
            let mut sz = BytesStart::new("w:sz");
            sz.push_attribute(("w:val", "28"));
            writer.write_event(Event::Empty(sz)).map_err(|e| e.to_string())?;
            writer
                .write_event(Event::End(BytesEnd::new("w:rPr")))
                .map_err(|e| e.to_string())?;
        }

        let mut t = BytesStart::new("w:t");
        t.push_attribute(("xml:space", "preserve"));
        writer.write_event(Event::Start(t)).map_err(|e| e.to_string())?;
        writer
            .write_event(Event::Text(BytesText::new(text)))
            .map_err(|e| e.to_string())?;
        writer
            .write_event(Event::End(BytesEnd::new("w:t")))
            .map_err(|e| e.to_string())?;
        writer
            .write_event(Event::End(BytesEnd::new("w:r")))
            .map_err(|e| e.to_string())?;
    }

    writer
        .write_event(Event::End(BytesEnd::new("w:p")))
        .map_err(|e| e.to_string())?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_docx_roundtrip() {
        let sections = vec![
            (Some("第一章 初遇".to_string()), "这是第一段话。\n这是第二段话。".to_string()),
            (Some("第二章 面试".to_string()), "测试中文 <特殊符号> & 引号“你好”。".to_string()),
        ];
        let bytes = build_docx_bytes(&sections).expect("build docx");
        let extracted = read_docx_bytes(&bytes).expect("read docx");
        assert!(extracted.contains("第一章 初遇"));
        assert!(extracted.contains("这是第一段话。"));
        assert!(extracted.contains("测试中文 <特殊符号> & 引号“你好”。"));
    }

    #[test]
    fn test_gb18030_decoding() {
        let (encoded, _, _) = GB18030.encode("中文测试内容");
        assert_eq!(decode_text_bytes(&encoded), "中文测试内容");
    }
}
