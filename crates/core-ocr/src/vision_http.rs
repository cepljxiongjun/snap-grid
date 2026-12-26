//! Built-in Qwen-VL (通义千问 / 阿里云百炼 DashScope) & OpenAI-compatible Multimodal Vision OCR backend.
//!
//! Zero OpenSSL / zero C compiler dependencies (100% MIT / Apache-2.0):
//! - **Windows**: Native `winhttp.dll` (built-in OS TLS supporting `https://dashscope.aliyuncs.com`
//!   and local `http://127.0.0.1:11434` out of the box).
//! - **Linux/macOS**: Built-in `std::net::TcpStream` for local `http://` servers (such as Ollama `qwen2.5vl`).

use core_models::{
    FormulaDisplayMode, FormulaDocument, ImageRegion, RecognizedDocument, TableCell, TableDocument,
};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::{OcrCapabilities, OcrEngine, OcrError, OcrMode, OcrOptions};

/// Official Alibaba Cloud DashScope OpenAI-compatible Chat Completions endpoint.
pub const DASHSCOPE_COMPATIBLE_ENDPOINT: &str =
    "https://dashscope.aliyuncs.com/compatible-mode/v1/chat/completions";

/// Built-in Qwen-VL & local Ollama presets for one-click configuration.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VisionPreset {
    /// DashScope `qwen-vl-ocr` — stable OCR model for Chinese/English/codes/tables/formulas.
    QwenVlOcr,
    /// DashScope `qwen3.5-ocr` — newest flagship Qwen OCR model (China Beijing region).
    Qwen35Ocr,
    /// DashScope `qwen-vl-max` — flagship Qwen general vision model.
    QwenVlMax,
    /// DashScope `qwen-vl-plus` — fast & cost-effective Qwen vision model.
    QwenVlPlus,
    /// Local Ollama `qwen2.5vl:7b` (`http://127.0.0.1:11434/v1/chat/completions`, offline).
    OllamaQwenVl,
}

impl VisionPreset {
    pub const ALL: [Self; 5] = [
        Self::QwenVlOcr,
        Self::Qwen35Ocr,
        Self::QwenVlMax,
        Self::QwenVlPlus,
        Self::OllamaQwenVl,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::QwenVlOcr => "千问 OCR (qwen-vl-ocr)",
            Self::Qwen35Ocr => "千问 3.5 OCR",
            Self::QwenVlMax => "千问 Max",
            Self::QwenVlPlus => "千问 Plus",
            Self::OllamaQwenVl => "本地 Ollama 千问",
        }
    }

    pub fn endpoint(self) -> &'static str {
        match self {
            Self::OllamaQwenVl => "http://127.0.0.1:11434/v1/chat/completions",
            _ => DASHSCOPE_COMPATIBLE_ENDPOINT,
        }
    }

    pub fn model(self) -> &'static str {
        match self {
            Self::QwenVlOcr => "qwen-vl-ocr",
            Self::Qwen35Ocr => "qwen3.5-ocr",
            Self::QwenVlMax => "qwen-vl-max",
            Self::QwenVlPlus => "qwen-vl-plus",
            Self::OllamaQwenVl => "qwen2.5vl:7b",
        }
    }
}

/// Connection settings for Qwen-VL / DashScope or any OpenAI-compatible Vision endpoint.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VisionApiConfig {
    /// Full chat completions URL, defaulting to Alibaba Cloud DashScope (`qwen-vl-ocr-latest`).
    pub endpoint: String,
    /// Bearer API key (DashScope `sk-...`, or empty for local Ollama).
    pub api_key: String,
    /// Vision model name, e.g. `qwen-vl-ocr-latest`, `qwen-vl-max-latest`, `qwen2.5vl:7b`.
    pub model: String,
}

impl Default for VisionApiConfig {
    fn default() -> Self {
        let env_key = std::env::var("DASHSCOPE_API_KEY").unwrap_or_default();
        Self {
            endpoint: VisionPreset::QwenVlOcr.endpoint().to_owned(),
            api_key: env_key,
            model: VisionPreset::QwenVlOcr.model().to_owned(),
        }
    }
}

impl VisionApiConfig {
    /// Applies a [`VisionPreset`] to `endpoint` and `model` while preserving the user's `api_key`.
    pub fn apply_preset(&mut self, preset: VisionPreset) {
        self.endpoint = preset.endpoint().to_owned();
        self.model = preset.model().to_owned();
    }
}

/// High-precision OCR engine powered by Qwen-VL (DashScope) or any OpenAI-compatible Vision model.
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
        "qwen-vision"
    }

    fn display_name(&self) -> &'static str {
        "通义千问 Qwen-VL 视觉 OCR"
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
        let raw_endpoint = self.config.endpoint.trim();
        let model = self.config.model.trim();
        if raw_endpoint.is_empty() || model.is_empty() {
            return Err(OcrError::Unavailable(
                "qwen-vision",
                "请先填写接口 URL 与千问模型名称".to_owned(),
            ));
        }
        let endpoint = normalize_chat_completions_url(raw_endpoint);

        if endpoint.contains("dashscope") && self.config.api_key.trim().is_empty() {
            return Err(OcrError::Unavailable(
                "qwen-vision",
                "使用阿里云百炼通义千问 API 需要填写 DashScope API Key（支持 Ctrl+V 粘贴，或切换到「本地 Ollama 千问」）".to_owned(),
            ));
        }

        if options.mode == OcrMode::Table && !image_has_meaningful_content(image) {
            return Err(OcrError::NotATable(
                "当前选区为空白、纯色或尺寸过小，已自动跳过表格识别".to_owned(),
            ));
        }

        let png_bytes = image
            .encode_png()
            .map_err(|e| OcrError::RecognitionFailed(format!("PNG 编码失败: {e}")))?;
        let data_url = format!("data:image/png;base64,{}", encode_base64(&png_bytes));

        let prompt = match options.mode {
            OcrMode::Table => {
                "请先判断图片中是否包含真正的表格（包括有框线表格，或明显按多行多列对齐的无框线数据表格）。如果图片不是表格（例如纯段落文字、代码片段、聊天记录、单行编号、普通界面或风景图），请不要强行构造表格，直接仅输出：NOT_A_TABLE。如果确实包含表格，请逐字符精确识别（特别注意区分英文字母 X 与 *、数字 0 与 O、序列号编号如 SOMX000938 与中文），只输出标准 GitHub Markdown 表格（| 列1 | 列2 |），不要输出任何额外解释或代码块标记。"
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
                        {
                            "type": "image_url",
                            "image_url": { "url": data_url }
                        },
                        {
                            "type": "text",
                            "text": prompt
                        }
                    ]
                }
            ]
        });

        let body_bytes = serde_json::to_vec(&body)
            .map_err(|e| OcrError::RecognitionFailed(format!("JSON 序列化失败: {e}")))?;

        let timeout_ms = options.timeout_ms.unwrap_or(45_000).min(120_000) as u32;
        let (status, response_bytes) =
            http_post_json(&endpoint, self.config.api_key.trim(), &body_bytes, timeout_ms)?;

        let parsed_res = serde_json::from_slice::<serde_json::Value>(&response_bytes);

        if let Ok(ref parsed) = parsed_res
            && let Some(err_msg) = parsed
                .pointer("/error/message")
                .and_then(|v| v.as_str())
                .or_else(|| parsed.get("message").and_then(|v| v.as_str()))
        {
            return Err(OcrError::RecognitionFailed(format!(
                "千问 API 错误 (HTTP {status}，模型 {model}): {err_msg}"
            )));
        }

        if status >= 400 {
            let hint = match status {
                401 | 403 => "API Key 无效或无权限，请检查 DashScope API Key（北京/新加坡地域 Key 需对应各自接口地址）",
                404 => "接口路径或模型名称不存在（请确认模型为 qwen-vl-ocr / qwen3.5-ocr / qwen-vl-max，且接口以 /chat/completions 结尾）",
                429 => "请求频率或额度已达上限",
                _ => "服务端返回错误状态码",
            };
            let body_preview: String = String::from_utf8_lossy(&response_bytes)
                .trim()
                .chars()
                .take(160)
                .collect();
            let detail = if body_preview.is_empty() {
                String::new()
            } else {
                format!(" | 响应: {body_preview}")
            };
            return Err(OcrError::RecognitionFailed(format!(
                "HTTP {status}（URL: {endpoint}，模型: {model}）：{hint}{detail}"
            )));
        }

        let parsed = parsed_res.map_err(|e| {
            let preview: String = String::from_utf8_lossy(&response_bytes)
                .chars()
                .take(180)
                .collect();
            OcrError::RecognitionFailed(format!(
                "HTTP {status} 响应不是有效 JSON ({e}) [URL: {endpoint}]: {preview}"
            ))
        })?;

        let raw_content = extract_message_content(&parsed).ok_or_else(|| {
            OcrError::RecognitionFailed("模型未返回 choices[0].message.content 内容".to_owned())
        })?;
        let content = strip_markdown_fences(&raw_content);

        match options.mode {
            OcrMode::Table => parse_vision_table_response(&content, image.width, image.height),
            OcrMode::Formula => {
                let cleaned = content.trim().trim_matches('$').trim().to_owned();
                Ok(RecognizedDocument::Formula(FormulaDocument::from_latex(
                    cleaned,
                    FormulaDisplayMode::Block,
                )))
            }
            OcrMode::Text | OcrMode::Auto => Ok(RecognizedDocument::PlainText(content)),
        }
    }
}

/// Fast local pre-check that rejects tiny or uniform solid-color captures before calling Vision APIs.
pub(crate) fn image_has_meaningful_content(image: &ImageRegion) -> bool {
    if image.width < 24 || image.height < 24 || image.rgba.len() < 4 {
        return false;
    }
    let step_x = (image.width / 32).max(1);
    let step_y = (image.height / 32).max(1);
    let first = &image.rgba[..3];
    let mut diff_samples = 0usize;

    let mut y = 0;
    while y < image.height {
        let mut x = 0;
        while x < image.width {
            let off = ((y * image.width + x) * 4) as usize;
            if off + 2 < image.rgba.len() {
                let dr = (image.rgba[off] as i16 - first[0] as i16).abs();
                let dg = (image.rgba[off + 1] as i16 - first[1] as i16).abs();
                let db = (image.rgba[off + 2] as i16 - first[2] as i16).abs();
                if dr + dg + db > 36 {
                    diff_samples += 1;
                    if diff_samples >= 12 {
                        return true;
                    }
                }
            }
            x += step_x;
        }
        y += step_y;
    }
    false
}

/// Parses a Vision LLM table response, returning [`OcrError::NotATable`] whenever the model
/// reports `NOT_A_TABLE` or fails to produce a genuine multi-row, multi-column Markdown table.
pub(crate) fn parse_vision_table_response(
    content: &str,
    width: u32,
    height: u32,
) -> Result<RecognizedDocument, OcrError> {
    let trimmed = content.trim();
    if trimmed.is_empty() || trimmed.to_ascii_uppercase().contains("NOT_A_TABLE") {
        return Err(OcrError::NotATable(
            "当前截图未检测到有效表格结构，已跳过表格识别".to_owned(),
        ));
    }

    let table = parse_markdown_table(trimmed, Some(format!("千问识别表格 {width}x{height}")));
    if table.rows < 2 || table.cols < 2 {
        return Err(OcrError::NotATable(
            "当前截图未包含多行多列表格结构，已跳过表格识别".to_owned(),
        ));
    }
    Ok(RecognizedDocument::Table(table))
}

/// Extracts assistant text from either string `content` or multimodal array `[{"type":"text","text":"..."}]`.
fn extract_message_content(parsed: &serde_json::Value) -> Option<String> {
    let content = parsed.pointer("/choices/0/message/content")?;
    if let Some(s) = content.as_str() {
        return Some(s.to_owned());
    }
    if let Some(arr) = content.as_array() {
        let joined: String = arr
            .iter()
            .filter_map(|part| part.get("text").and_then(|t| t.as_str()))
            .collect::<Vec<_>>()
            .join("\n");
        if !joined.is_empty() {
            return Some(joined);
        }
    }
    None
}

/// Strips optional ```markdown / ```latex fences returned by vision LLMs.
fn strip_markdown_fences(raw: &str) -> String {
    let trimmed = raw.trim();
    if let Some(rest) = trimmed.strip_prefix("```") {
        let after_lang = rest.find('\n').map(|idx| &rest[idx + 1..]).unwrap_or(rest);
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
            let port = p
                .parse::<u16>()
                .map_err(|_| OcrError::RecognitionFailed(format!("无效端口号: {p}")))?;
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
) -> Result<(u32, Vec<u8>), OcrError> {
    use std::ptr::{null, null_mut};

    use windows_sys::Win32::Networking::WinHttp::{
        WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_FLAG_SECURE, WINHTTP_QUERY_FLAG_NUMBER,
        WINHTTP_QUERY_STATUS_CODE, WinHttpCloseHandle, WinHttpConnect, WinHttpOpen,
        WinHttpOpenRequest, WinHttpQueryDataAvailable, WinHttpQueryHeaders, WinHttpReadData,
        WinHttpReceiveResponse, WinHttpSendRequest, WinHttpSetTimeouts,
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
                "发送 HTTP 请求失败，请检查网络、代理或本地 Ollama 服务是否已启动".to_owned(),
            ));
        }

        if WinHttpReceiveResponse(req.0, null_mut()) == 0 {
            return Err(OcrError::RecognitionFailed(
                "等待千问模型接口响应超时或连接中断".to_owned(),
            ));
        }

        let mut status_code: u32 = 200;
        let mut status_len = std::mem::size_of::<u32>() as u32;
        WinHttpQueryHeaders(
            req.0,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            null(),
            (&mut status_code as *mut u32) as *mut core::ffi::c_void,
            &mut status_len,
            null_mut(),
        );

        let mut response = Vec::new();
        loop {
            let mut avail = 0u32;
            if WinHttpQueryDataAvailable(req.0, &mut avail) == 0 {
                return Err(OcrError::RecognitionFailed("读取响应长度失败".to_owned()));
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

        Ok((status_code, response))
    }
}

#[cfg(not(target_os = "windows"))]
fn http_post_json(
    url: &str,
    api_key: &str,
    body: &[u8],
    timeout_ms: u32,
) -> Result<(u32, Vec<u8>), OcrError> {
    use std::io::{Read, Write};
    use std::net::TcpStream;
    use std::time::Duration;

    let parsed = parse_http_url(url)?;
    if parsed.https {
        return Err(OcrError::Unavailable(
            "qwen-vision",
            "Linux/macOS 当前内置本地 http:// 视觉模型连接（如 Ollama http://127.0.0.1:11434）；Windows 端原生支持 https://dashscope.aliyuncs.com".to_owned(),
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
    let header_str = String::from_utf8_lossy(&raw[..split]);
    let status = header_str
        .lines()
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .and_then(|code| code.parse::<u32>().ok())
        .unwrap_or(200);
    Ok((status, raw[split + 4..].to_vec()))
}

/// Normalizes OpenAI-compatible base URLs so users can paste either a full
/// `.../chat/completions` URL or a base URL like `https://dashscope.aliyuncs.com/compatible-mode/v1`
/// or `http://127.0.0.1:11434`.
pub fn normalize_chat_completions_url(raw: &str) -> String {
    let trimmed = raw.trim().trim_end_matches('/');
    if trimmed.ends_with("/chat/completions") {
        return trimmed.to_owned();
    }
    if trimmed.ends_with("/v1") || trimmed.ends_with("/compatible-mode/v1") {
        return format!("{trimmed}/chat/completions");
    }
    if let Some(rest) = trimmed
        .strip_prefix("https://")
        .or_else(|| trimmed.strip_prefix("http://"))
        && !rest.contains('/')
    {
        return format!("{trimmed}/v1/chat/completions");
    }
    trimmed.to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_dashscope_and_ollama_base_urls() {
        assert_eq!(
            normalize_chat_completions_url("https://dashscope.aliyuncs.com/compatible-mode/v1"),
            "https://dashscope.aliyuncs.com/compatible-mode/v1/chat/completions"
        );
        assert_eq!(
            normalize_chat_completions_url("https://dashscope.aliyuncs.com/compatible-mode/v1/"),
            "https://dashscope.aliyuncs.com/compatible-mode/v1/chat/completions"
        );
        assert_eq!(
            normalize_chat_completions_url("http://127.0.0.1:11434"),
            "http://127.0.0.1:11434/v1/chat/completions"
        );
        assert_eq!(
            normalize_chat_completions_url(
                "https://dashscope.aliyuncs.com/compatible-mode/v1/chat/completions"
            ),
            "https://dashscope.aliyuncs.com/compatible-mode/v1/chat/completions"
        );
    }

    #[test]
    fn encodes_base64_parses_array_content_and_markdown_table() {
        assert_eq!(encode_base64(b"SnapGrid"), "U25hcEdyaWQ=");

        let resp = json!({
            "choices": [{
                "message": {
                    "content": [
                        { "type": "text", "text": "| 编号 | 名称 |\n| --- | --- |\n| SOMX000938 | 测试项 |" }
                    ]
                }
            }]
        });
        let extracted = extract_message_content(&resp).expect("array content extracted");
        let table = parse_markdown_table(&strip_markdown_fences(&extracted), None);
        assert_eq!((table.rows, table.cols), (2, 2));
        assert_eq!(
            table.cell_at(1, 0).map(|c| c.text.as_str()),
            Some("SOMX000938")
        );
    }

    #[test]
    fn skips_non_table_responses_and_blank_images() {
        let blank = ImageRegion::from_rgba(64, 64, vec![255; 64 * 64 * 4], None, 1.0)
            .expect("valid blank region");
        assert!(!image_has_meaningful_content(&blank));

        let err = parse_vision_table_response("NOT_A_TABLE", 400, 200)
            .expect_err("NOT_A_TABLE should be skipped");
        assert!(matches!(err, OcrError::NotATable(_)));

        let prose_err = parse_vision_table_response("这是一段普通文字，没有表格。", 400, 200)
            .expect_err("plain prose should be skipped");
        assert!(matches!(prose_err, OcrError::NotATable(_)));

        let valid = parse_vision_table_response(
            "| 编号 | 名称 |\n| --- | --- |\n| SOMX000938 | 伺服电机 |",
            400,
            200,
        )
        .expect("valid markdown table should parse");
        assert!(matches!(valid, RecognizedDocument::Table(t) if t.rows == 2 && t.cols == 2));
    }
}
