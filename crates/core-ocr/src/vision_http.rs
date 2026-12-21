//! Optional OpenAI-compatible Multimodal Vision OCR backend (MIT / Apache-2.0, zero OpenSSL/C deps).
//!
//! Works with local Ollama (`http://127.0.0.1:11434/v1/chat/completions`, e.g., `qwen2.5vl` / `minicpm-v`),
//! LM Studio, vLLM, or cloud OpenAI-compatible vision APIs (Qwen-VL, DeepSeek, GPT-4o, Gemini).
//! On Windows, HTTPS & HTTP requests run natively through `winhttp.dll` (built-in OS TLS).

use core_models::{
    FormulaDisplayMode, FormulaDocument, ImageRegion, RecognizedDocument, TableCell, TableDocument,
};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::{OcrCapabilities, OcrEngine, OcrError, OcrMode, OcrOptions};

/// Connection settings for an OpenAI-compatible Vision Chat Completions endpoint.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VisionApiConfig {
    /// Full chat completions URL, e.g. `http://127.0.0.1:11434/v1/chat/completions`
    /// or `https://dashscope.aliyuncs.com/compatible-mode/v1/chat/completions`.
    pub endpoint: String,
    /// Optional Bearer API key (may be empty for local Ollama / LM Studio).
    pub api_key: String,
    /// Vision model name, e.g. `qwen2.5vl:7b`, `qwen-vl-max`, `gpt-4o-mini`.
    pub model: String,
}

impl Default for VisionApiConfig {
    fn default() -> Self {
        Self {
            endpoint: "http://127.0.0.1:11434/v1/chat/completions".to_owned(),
            api_key: String::new(),
            model: "qwen2.5vl:7b".to_owned(),
        }
    }
}

/// High-precision OCR engine delegating image transcription to an OpenAI-compatible Vision model.
#[derive(Debug, Clone)]
pub struct OpenAiVisionOcrEngine {
    config: VisionApiConfig,
}

impl OpenAiVisionOcrEngine {
    pub fn new(config: VisionApiConfig) -> Self {
        Self { config }
    }
}

impl OcrEngine for OpenAiVisionOcrEngine {
    fn id(&self) -> &'static str {
        "openai-vision"
    }

    fn display_name(&self) -> &'static str {
        "高精度视觉模型 OCR（兼容 OpenAI / Ollama）"
    }

    fn capabilities(&self) -> OcrCapabilities {
        OcrCapabilities {
            supports_text: true,
            supports_table: true,
            supports_formula: true,
            requires_network: true,
        }
    }

    fn recognize(
        &self,
        image: &ImageRegion,
        options: &OcrOptions,
    ) -> Result<RecognizedDocument, OcrError> {
        let endpoint = self.config.endpoint.trim();
        let model = self.config.model.trim();
        if endpoint.is_empty() || model.is_empty() {
            return Err(OcrError::Unavailable(
                "openai-vision",
                "请先填写视觉模型接口地址（Endpoint）与模型名称（Model）".to_owned(),
            ));
        }

        let png_bytes = image
            .encode_png()
            .map_err(|e| OcrError::RecognitionFailed(format!("PNG 编码失败: {e}")))?;
        let data_url = format!("data:image/png;base64,{}", encode_base64(&png_bytes));

        let prompt = match options.mode {
            OcrMode::Table => {
                "请精确识别图片中的表格内容，逐字符忠实转录（特别注意区分英文字母 X、数字 0/O、编号与中文），只输出标准 GitHub Markdown 表格（| 列1 | 列2 |），不要输出任何额外解释或代码块标记。"
            }
            OcrMode::Formula => {
                "请精确识别图片中的数学公式，只输出纯 LaTeX 代码（不要包含 $$ 或 ```latex 包裹，不要输出解释）。"
            }
            OcrMode::Text | OcrMode::Auto => {
                "请逐字精确识别图片中的所有文字、字母与数字编号（严格区分 X 与 *、0 与 O、英文编号与汉字），保持原始换行，只输出识别结果本身，不要添加任何解释。"
            }
        };

        let body = json!({
            "model": model,
            "temperature": 0.0,
            "messages": [
                {
                    "role": "user",
                    "content": [
                        { "type": "text", "text": prompt },
                        { "type": "image_url", "image_url": { "url": data_url } }
                    ]
                }
            ]
        });

        let body_bytes = serde_json::to_vec(&body)
            .map_err(|e| OcrError::RecognitionFailed(format!("JSON 序列化失败: {e}")))?;

        let timeout_ms = options.timeout_ms.unwrap_or(30_000).min(120_000) as u32;
        let response_bytes =
            http_post_json(endpoint, self.config.api_key.trim(), &body_bytes, timeout_ms)?;

        let parsed: serde_json::Value = serde_json::from_slice(&response_bytes)
            .map_err(|e| OcrError::RecognitionFailed(format!("解析接口 JSON 响应失败: {e}")))?;

        if let Some(err_msg) = parsed
            .pointer("/error/message")
            .and_then(|v| v.as_str())
        {
            return Err(OcrError::RecognitionFailed(format!("API 错误: {err_msg}")));
        }

        let content = parsed
            .pointer("/choices/0/message/content")
            .and_then(|v| v.as_str())
            .map(strip_markdown_fences)
            .ok_or_else(|| {
                OcrError::RecognitionFailed("接口未返回 choices[0].message.content".to_owned())
            })?;

        match options.mode {
            OcrMode::Table => {
                let table = parse_markdown_table(
                    &content,
                    Some(format!("视觉识别表格 {}x{}", image.width, image.height)),
                );
                if table.rows == 0 {
                    Ok(RecognizedDocument::PlainText(content))
                } else {
                    Ok(RecognizedDocument::Table(table))
                }
            }
            OcrMode::Formula => {
                let cleaned = content
                    .trim()
                    .trim_matches('$')
                    .trim()
                    .to_owned();
                Ok(RecognizedDocument::Formula(FormulaDocument::from_latex(
                    cleaned,
                    FormulaDisplayMode::Block,
                )))
            }
            OcrMode::Text | OcrMode::Auto => Ok(RecognizedDocument::PlainText(content)),
        }
    }
}

/// Strips optional ```markdown / ```latex fences returned by some vision LLMs.
fn strip_markdown_fences(raw: &str) -> String {
    let trimmed = raw.trim();
    if let Some(rest) = trimmed.strip_prefix("```") {
        let after_lang = rest
            .find('\n')
            .map(|idx| &rest[idx + 1..])
            .unwrap_or(rest);
        after_lang
            .trim_end()
            .strip_suffix("```")
            .unwrap_or(after_lang)
            .trim()
            .to_owned()
    } else {
        trimmed.to_owned()
    }
}

/// Parses a Markdown pipe table (`| A | B |`) into a structured [`TableDocument`].
pub fn parse_markdown_table(markdown: &str, title: Option<String>) -> TableDocument {
    let mut rows: Vec<Vec<String>> = Vec::new();
    for line in markdown.lines() {
        let trimmed = line.trim();
        if !trimmed.contains('|') {
            continue;
        }
        let inner = trimmed
            .strip_prefix('|')
            .unwrap_or(trimmed)
            .strip_suffix('|')
            .unwrap_or(trimmed);
        let cells: Vec<String> = inner.split('|').map(|c| c.trim().to_owned()).collect();
        if cells.is_empty() {
            continue;
        }
        // Skip GFM separator line (`| --- | :---: | ---: |`)
        let is_sep = cells
            .iter()
            .all(|c| !c.is_empty() && c.chars().all(|ch| matches!(ch, '-' | ':' | ' ')));
        if is_sep {
            continue;
        }
        rows.push(cells);
    }

    let num_rows = rows.len() as u32;
    let num_cols = rows.iter().map(|r| r.len()).max().unwrap_or(0) as u32;
    let mut doc = TableDocument::new(num_rows, num_cols);
    doc.title = title;

    for (r_idx, row) in rows.into_iter().enumerate() {
        for (c_idx, text) in row.into_iter().enumerate() {
            let cell = if r_idx == 0 {
                TableCell::header(r_idx as u32, c_idx as u32, text)
            } else {
                TableCell::new(r_idx as u32, c_idx as u32, text)
            };
            doc.cells.push(cell);
        }
    }

    doc
}

/// Pure-Rust standard Base64 encoder (RFC 4648) with zero external crate dependencies.
fn encode_base64(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    let mut chunks = input.chunks_exact(3);
    for chunk in &mut chunks {
        let n = ((chunk[0] as u32) << 16) | ((chunk[1] as u32) << 8) | (chunk[2] as u32);
        out.push(TABLE[((n >> 18) & 0x3F) as usize] as char);
        out.push(TABLE[((n >> 12) & 0x3F) as usize] as char);
        out.push(TABLE[((n >> 6) & 0x3F) as usize] as char);
        out.push(TABLE[(n & 0x3F) as usize] as char);
    }
    let rem = chunks.remainder();
    match rem.len() {
        1 => {
            let n = (rem[0] as u32) << 16;
            out.push(TABLE[((n >> 18) & 0x3F) as usize] as char);
            out.push(TABLE[((n >> 12) & 0x3F) as usize] as char);
            out.push('=');
            out.push('=');
        }
        2 => {
            let n = ((rem[0] as u32) << 16) | ((rem[1] as u32) << 8);
            out.push(TABLE[((n >> 18) & 0x3F) as usize] as char);
            out.push(TABLE[((n >> 12) & 0x3F) as usize] as char);
            out.push(TABLE[((n >> 6) & 0x3F) as usize] as char);
            out.push('=');
        }
        _ => {}
    }
    out
}

struct ParsedUrl<'a> {
    https: bool,
    host: &'a str,
    port: u16,
    path: &'a str,
}

fn parse_http_url(url: &str) -> Result<ParsedUrl<'_>, OcrError> {
    let (https, rest) = if let Some(r) = url.strip_prefix("https://") {
        (true, r)
    } else if let Some(r) = url.strip_prefix("http://") {
        (false, r)
    } else {
        return Err(OcrError::RecognitionFailed(
            "接口地址必须以 http:// 或 https:// 开头".to_owned(),
        ));
    };

    let (authority, path) = match rest.find('/') {
        Some(idx) => (&rest[..idx], &rest[idx..]),
        None => (rest, "/"),
    };
    let (host, port) = match authority.rsplit_once(':') {
        Some((h, p)) if !h.contains(']') => {
            let port = p.parse::<u16>().map_err(|_| {
                OcrError::RecognitionFailed(format!("无效端口号: {p}"))
            })?;
            (h, port)
        }
        _ => (authority, if https { 443 } else { 80 }),
    };

    if host.is_empty() {
        return Err(OcrError::RecognitionFailed("接口地址缺少主机名".to_owned()));
    }

    Ok(ParsedUrl {
        https,
        host,
        port,
        path,
    })
}

#[cfg(target_os = "windows")]
#[allow(unsafe_code)]
fn http_post_json(
    url: &str,
    api_key: &str,
    body: &[u8],
    timeout_ms: u32,
) -> Result<Vec<u8>, OcrError> {
    use std::ptr::{null, null_mut};

    use windows_sys::Win32::Networking::WinHttp::{
        WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_FLAG_SECURE, WinHttpCloseHandle,
        WinHttpConnect, WinHttpOpen, WinHttpOpenRequest, WinHttpQueryDataAvailable,
        WinHttpReadData, WinHttpReceiveResponse, WinHttpSendRequest, WinHttpSetTimeouts,
    };

    fn wide_null(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    struct HandleGuard(*mut core::ffi::c_void);
    impl Drop for HandleGuard {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe {
                    WinHttpCloseHandle(self.0);
                }
            }
        }
    }

    let parsed = parse_http_url(url)?;

    unsafe {
        let agent = wide_null("SnapGrid/0.3");
        let session = HandleGuard(WinHttpOpen(
            agent.as_ptr(),
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
            null(),
            null(),
            0,
        ));
        if session.0.is_null() {
            return Err(OcrError::RecognitionFailed("WinHttpOpen 失败".to_owned()));
        }

        let t = timeout_ms.min(i32::MAX as u32) as i32;
        WinHttpSetTimeouts(session.0, t, t, t, t);

        let host_w = wide_null(parsed.host);
        let conn = HandleGuard(WinHttpConnect(session.0, host_w.as_ptr(), parsed.port, 0));
        if conn.0.is_null() {
            return Err(OcrError::RecognitionFailed(format!(
                "无法连接到 {}:{}",
                parsed.host, parsed.port
            )));
        }

        let verb_w = wide_null("POST");
        let path_w = wide_null(parsed.path);
        let flags = if parsed.https { WINHTTP_FLAG_SECURE } else { 0 };
        let req = HandleGuard(WinHttpOpenRequest(
            conn.0,
            verb_w.as_ptr(),
            path_w.as_ptr(),
            null(),
            null(),
            null(),
            flags,
        ));
        if req.0.is_null() {
            return Err(OcrError::RecognitionFailed(
                "WinHttpOpenRequest 失败".to_owned(),
            ));
        }

        let mut headers = String::from("Content-Type: application/json\r\n");
        if !api_key.is_empty() {
            headers.push_str(&format!("Authorization: Bearer {api_key}\r\n"));
        }
        let headers_w = wide_null(&headers);

        let sent = WinHttpSendRequest(
            req.0,
            headers_w.as_ptr(),
            u32::MAX,
            body.as_ptr() as *const core::ffi::c_void,
            body.len() as u32,
            body.len() as u32,
            0,
        );
        if sent == 0 {
            return Err(OcrError::RecognitionFailed(
                "发送 HTTP 请求失败，请检查网络、代理或本地模型服务是否已启动".to_owned(),
            ));
        }

        if WinHttpReceiveResponse(req.0, null_mut()) == 0 {
            return Err(OcrError::RecognitionFailed(
                "等待模型接口响应超时或连接中断".to_owned(),
            ));
        }

        let mut response = Vec::new();
        loop {
            let mut avail = 0u32;
            if WinHttpQueryDataAvailable(req.0, &mut avail) == 0 {
                return Err(OcrError::RecognitionFailed(
                    "读取响应长度失败".to_owned(),
                ));
            }
            if avail == 0 {
                break;
            }
            let mut chunk = vec![0u8; avail as usize];
            let mut read = 0u32;
            if WinHttpReadData(
                req.0,
                chunk.as_mut_ptr() as *mut core::ffi::c_void,
                avail,
                &mut read,
            ) == 0
            {
                return Err(OcrError::RecognitionFailed("读取响应体失败".to_owned()));
            }
            response.extend_from_slice(&chunk[..read as usize]);
        }

        Ok(response)
    }
}

#[cfg(not(target_os = "windows"))]
fn http_post_json(
    url: &str,
    api_key: &str,
    body: &[u8],
    timeout_ms: u32,
) -> Result<Vec<u8>, OcrError> {
    use std::io::{Read, Write};
    use std::net::TcpStream;
    use std::time::Duration;

    let parsed = parse_http_url(url)?;
    if parsed.https {
        return Err(OcrError::Unavailable(
            "openai-vision",
            "非 Windows 平台当前仅内置本地 http:// 视觉模型连接（如 Ollama http://127.0.0.1:11434）；Windows 端原生支持 https://".to_owned(),
        ));
    }

    let addr = format!("{}:{}", parsed.host, parsed.port);
    let mut stream = TcpStream::connect(&addr)
        .map_err(|e| OcrError::RecognitionFailed(format!("无法连接 {addr}: {e}")))?;
    let timeout = Some(Duration::from_millis(timeout_ms as u64));
    let _ = stream.set_read_timeout(timeout);
    let _ = stream.set_write_timeout(timeout);

    let mut req = format!(
        "POST {} HTTP/1.1\r\nHost: {}:{}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n",
        parsed.path, parsed.host, parsed.port, body.len()
    );
    if !api_key.is_empty() {
        req.push_str(&format!("Authorization: Bearer {api_key}\r\n"));
    }
    req.push_str("\r\n");

    stream
        .write_all(req.as_bytes())
        .and_then(|_| stream.write_all(body))
        .map_err(|e| OcrError::RecognitionFailed(format!("写入请求失败: {e}")))?;

    let mut raw = Vec::new();
    stream
        .read_to_end(&mut raw)
        .map_err(|e| OcrError::RecognitionFailed(format!("读取响应失败: {e}")))?;

    let split = raw
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .ok_or_else(|| OcrError::RecognitionFailed("无效的 HTTP 响应格式".to_owned()))?;
    Ok(raw[split + 4..].to_vec())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_base64_and_parses_markdown_table() {
        assert_eq!(encode_base64(b"SnapGrid"), "U25hcEdyaWQ=");
        let md = "```markdown\n| 编号 | 名称 |\n| --- | --- |\n| SOMX000938 | 测试项 |\n```";
        let cleaned = strip_markdown_fences(md);
        let table = parse_markdown_table(&cleaned, None);
        assert_eq!((table.rows, table.cols), (2, 2));
        assert_eq!(
            table.cell_at(1, 0).map(|c| c.text.as_str()),
            Some("SOMX000938")
        );
    }
}
