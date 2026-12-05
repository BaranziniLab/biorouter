use crate::safe_fetch::{FetchError, FetchRefused, SafeFetch};
use crate::secret_guard::SecretGuard;
use biorouter_sandbox::bounded_fs::authorized_exact_read;
use reqwest::Url;
use rmcp::{
    handler::server::{router::tool::ToolRouter, wrapper::Parameters},
    model::{
        AnnotateAble, CallToolResult, Content, ErrorCode, ErrorData, Implementation,
        ListResourcesResult, Meta, PaginatedRequestParams, RawResource, ReadResourceRequestParams,
        ReadResourceResult, Resource, ResourceContents, ServerCapabilities, ServerInfo,
    },
    schemars::JsonSchema,
    service::RequestContext,
    tool, tool_handler, tool_router, RoleServer, ServerHandler,
};
use serde::{Deserialize, Serialize};
use std::{collections::HashMap, fs, path::PathBuf, sync::Arc, sync::Mutex};

mod docx_tool;
mod pdf_tool;
mod xlsx_tool;

const MAX_INLINE_WEB_CONTENT_BYTES: usize = 128 * 1024;
const MAX_XLSX_SNAPSHOT_BYTES: u64 = 64 * 1024 * 1024;

/// `web_scrape` HTTP hardening (issue #25): a browser-compatible UA (the old
/// bare `biorouter/1.0` was bot-flagged into 403s), a request timeout (a hung
/// server used to hang the tool indefinitely), and one retry on transient
/// failures only — connect errors, 429, and 5xx. A timed-out request is NOT
/// retried: the client already waited the full timeout, so retrying a hung
/// server would double worst-case latency.
const WEB_SCRAPE_USER_AGENT: &str = "Mozilla/5.0 (compatible; biorouter/1.0)";
const WEB_SCRAPE_TIMEOUT_SECS: u64 = 30;
const WEB_SCRAPE_RETRY_BACKOFF_MS: u64 = 500;

/// Whether a non-success status is worth one retry: 429 and 5xx are transient;
/// 4xx client errors (403/404/…) are deterministic — an identical retry cannot
/// succeed.
fn web_scrape_status_is_retryable(status: reqwest::StatusCode) -> bool {
    status.as_u16() == 429 || status.is_server_error()
}

/// Per-status recovery hint appended to the error text. The status code itself
/// stays in the message — the tool-error classifier keys on it ('403' →
/// permission_denied, '404' → not_found, '429' → transient), so it is
/// load-bearing, and the hint tells the model what to do instead of retrying.
fn web_scrape_status_hint(status: reqwest::StatusCode) -> &'static str {
    match status.as_u16() {
        403 => {
            " The site blocks automated clients. Try an alternative source, \
                 or open it in the Biorouter Browser (browser_open) if it is available."
        }
        404 => " The URL does not exist. Verify the URL or pick another source.",
        429 => {
            " The site is rate-limiting requests. Wait before retrying, or use \
                 another source."
        }
        code if (500..600).contains(&code) => {
            " The server failed. Retry later or use another source."
        }
        _ => "",
    }
}

/// A URL the address rule refused. `INVALID_PARAMS`, because the model chose the
/// URL and a retry of the same one is refused again.
fn web_scrape_refusal(refused: FetchRefused) -> ErrorData {
    ErrorData::new(ErrorCode::INVALID_PARAMS, refused.to_string(), None)
}

fn bounded_web_content(content: &str) -> (&str, bool) {
    if content.len() <= MAX_INLINE_WEB_CONTENT_BYTES {
        return (content, false);
    }

    let mut end = MAX_INLINE_WEB_CONTENT_BYTES;
    while !content.is_char_boundary(end) {
        end -= 1;
    }
    (
        content
            .get(..end)
            .expect("bounded web content must end on a character boundary"),
        true,
    )
}

/// Enum for save_as parameter in web_scrape tool
#[derive(Debug, Serialize, Deserialize, JsonSchema, Clone, Default)]
#[serde(rename_all = "lowercase")]
pub enum SaveAsFormat {
    /// Save as text (for HTML pages)
    #[default]
    Text,
    /// Save as JSON (for API responses)
    Json,
    /// Save as binary (for images and other files)
    Binary,
}

/// Parameters for the web_scrape tool
#[derive(Debug, Serialize, Deserialize, JsonSchema)]
pub struct WebScrapeParams {
    /// The URL to fetch content from
    pub url: String,
    /// Format of the response.
    #[serde(default)]
    pub save_as: SaveAsFormat,
}

/// Enum for command parameter in cache tool
#[derive(Debug, Serialize, Deserialize, JsonSchema, Clone)]
#[serde(rename_all = "lowercase")]
pub enum CacheCommand {
    /// List all cached files
    List,
    /// View content of a cached file
    View,
    /// Delete a cached file
    Delete,
    /// Clear all cached files
    Clear,
}

/// Parameters for the cache tool
#[derive(Debug, Serialize, Deserialize, JsonSchema)]
pub struct CacheParams {
    /// The command to perform
    pub command: CacheCommand,
    /// Path to the cached file for view/delete commands
    pub path: Option<String>,
}

/// Parameters for the pdf_tool
/// Enum for operation parameter in pdf_tool
#[derive(Debug, Serialize, Deserialize, JsonSchema, Clone)]
#[serde(rename_all = "snake_case")]
pub enum PdfOperation {
    /// Extract all text content from the PDF
    ExtractText,
    /// Extract and save embedded images to PNG files
    ExtractImages,
}

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
pub struct PdfToolParams {
    /// Path to the PDF file
    pub path: String,
    /// Operation to perform on the PDF
    pub operation: PdfOperation,
}

/// Enum for operation parameter in docx_tool
#[derive(Debug, Serialize, Deserialize, JsonSchema, Clone)]
#[serde(rename_all = "snake_case")]
pub enum DocxOperation {
    /// Extract all text content and structure from the DOCX
    ExtractText,
    /// Create a new DOCX or update existing one with provided content
    UpdateDoc,
}

/// Enum for update mode in docx_tool params
#[derive(Debug, Serialize, Deserialize, JsonSchema, Clone, Default)]
#[serde(rename_all = "snake_case")]
pub enum DocxUpdateMode {
    /// Add content to end of document (default)
    #[default]
    Append,
    /// Replace specific text with new content
    Replace,
    /// Add content with specific heading level and styling
    Structured,
    /// Add an image to the document (with optional caption)
    AddImage,
}

/// Enum for text alignment in docx_tool params
#[derive(Debug, Serialize, Deserialize, JsonSchema, Clone)]
#[serde(rename_all = "lowercase")]
pub enum TextAlignment {
    /// Left alignment
    Left,
    /// Center alignment
    Center,
    /// Right alignment
    Right,
    /// Justified alignment
    Justified,
}

/// Styling options for text in docx_tool
#[derive(Debug, Serialize, Deserialize, JsonSchema, Clone, Default)]
pub struct DocxTextStyle {
    /// Make text bold
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bold: Option<bool>,
    /// Make text italic
    #[serde(skip_serializing_if = "Option::is_none")]
    pub italic: Option<bool>,
    /// Make text underlined
    #[serde(skip_serializing_if = "Option::is_none")]
    pub underline: Option<bool>,
    /// Font size in points
    #[serde(skip_serializing_if = "Option::is_none")]
    pub size: Option<u32>,
    /// Text color in hex format (e.g., 'FF0000' for red)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    /// Text alignment
    #[serde(skip_serializing_if = "Option::is_none")]
    pub alignment: Option<TextAlignment>,
}

/// Additional parameters for update_doc operation
#[derive(Debug, Serialize, Deserialize, JsonSchema, Clone, Default)]
pub struct DocxUpdateParams {
    /// Update mode (default: append)
    #[serde(default)]
    pub mode: DocxUpdateMode,
    /// Text to replace (required for replace mode)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub old_text: Option<String>,
    /// Heading level for structured mode (e.g., 'Heading1', 'Heading2')
    #[serde(skip_serializing_if = "Option::is_none")]
    pub level: Option<String>,
    /// Path to the image file (required for add_image mode)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub image_path: Option<String>,
    /// Image width in pixels (optional)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub width: Option<u32>,
    /// Image height in pixels (optional)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub height: Option<u32>,
    /// Styling options for the text
    #[serde(skip_serializing_if = "Option::is_none")]
    pub style: Option<DocxTextStyle>,
}

/// Parameters for the docx_tool
#[derive(Debug, Serialize, Deserialize, JsonSchema)]
pub struct DocxToolParams {
    /// Path to the DOCX file
    pub path: String,
    /// Operation to perform on the DOCX
    pub operation: DocxOperation,
    /// Content to write (required for update_doc operation)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub content: Option<String>,
    /// Additional parameters for update_doc operation
    #[serde(skip_serializing_if = "Option::is_none")]
    pub params: Option<DocxUpdateParams>,
}

/// Parameters for the xlsx_tool
/// Enum for operation parameter in xlsx_tool
#[derive(Debug, Serialize, Deserialize, JsonSchema, Clone)]
#[serde(rename_all = "snake_case")]
pub enum XlsxOperation {
    /// List all worksheets in the workbook
    ListWorksheets,
    /// Get column names from a worksheet
    GetColumns,
    /// Get values and formulas from a cell range
    GetRange,
    /// Search for text in a worksheet
    FindText,
    /// Update a single cell's value
    UpdateCell,
    /// Get value and formula from a specific cell
    GetCell,
    /// Save changes back to the file
    Save,
}

impl XlsxOperation {
    fn access(&self) -> DocumentAccess {
        match self {
            Self::ListWorksheets
            | Self::GetColumns
            | Self::GetRange
            | Self::FindText
            | Self::GetCell => DocumentAccess::Read,
            Self::UpdateCell | Self::Save => DocumentAccess::Write,
        }
    }
}

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
pub struct XlsxToolParams {
    /// Path to the XLSX file
    pub path: String,
    /// Operation to perform on the XLSX file
    pub operation: XlsxOperation,
    /// Worksheet name (if not provided, uses first worksheet)
    pub worksheet: Option<String>,
    /// Cell range in A1 notation (e.g., 'A1:C10') for get_range operation
    pub range: Option<String>,
    /// Text to search for in find_text operation
    pub search_text: Option<String>,
    /// Whether search should be case-sensitive
    #[serde(default)]
    pub case_sensitive: bool,
    /// Row number for update_cell and get_cell operations
    pub row: Option<u64>,
    /// Column number for update_cell and get_cell operations
    pub col: Option<u64>,
    /// New value for update_cell operation
    pub value: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DocumentAccess {
    Read,
    Write,
}

#[derive(Debug, Clone, Copy)]
pub enum DocumentTool {
    Docx,
    Pdf,
    Xlsx,
}

impl DocumentTool {
    pub fn from_prefixed_name(name: &str) -> Option<Self> {
        match name {
            "webdocuments__docx_tool" => Some(Self::Docx),
            "webdocuments__pdf_tool" => Some(Self::Pdf),
            "webdocuments__xlsx_tool" => Some(Self::Xlsx),
            _ => None,
        }
    }

    pub fn prefixed_name(self) -> &'static str {
        match self {
            Self::Docx => "webdocuments__docx_tool",
            Self::Pdf => "webdocuments__pdf_tool",
            Self::Xlsx => "webdocuments__xlsx_tool",
        }
    }

    pub fn access(self, arguments: Option<&rmcp::model::JsonObject>) -> Option<DocumentAccess> {
        use DocumentAccess::{Read, Write};

        let operation = arguments?.get("operation")?;
        match self {
            Self::Docx => match DocxOperation::deserialize(operation).ok()? {
                DocxOperation::ExtractText => Some(Read),
                DocxOperation::UpdateDoc => Some(Write),
            },
            Self::Pdf => match PdfOperation::deserialize(operation).ok()? {
                PdfOperation::ExtractText => Some(Read),
                PdfOperation::ExtractImages => Some(Write),
            },
            Self::Xlsx => Some(XlsxOperation::deserialize(operation).ok()?.access()),
        }
    }

    /// Whether the call opens its document through folder admission's
    /// exact-read token. Every read does, and so does PDF image extraction:
    /// it is graded a write because it saves files, and those go only into
    /// Biorouter's own cache, but what it opens is the PDF the call names,
    /// read the way a text extraction reads it.
    pub fn reads_through_admission(self, arguments: Option<&rmcp::model::JsonObject>) -> bool {
        match self {
            Self::Pdf => self.access(arguments).is_some(),
            Self::Docx | Self::Xlsx => self.access(arguments) == Some(DocumentAccess::Read),
        }
    }
}

#[derive(Clone, Copy)]
enum DocumentReadMode {
    Standalone,
    AppBrokered,
}

/// Web & Documents MCP Server using official RMCP SDK
#[derive(Clone)]
pub struct WebDocumentsServer {
    tool_router: ToolRouter<Self>,
    document_read_mode: DocumentReadMode,
    cache_dir: PathBuf,
    /// Whether `cache_dir` is Biorouter's own cache folder. When this machine
    /// has none Biorouter can find, the cache falls back to a fixed name in
    /// the shared temporary folder, which another account on the computer
    /// could have created first.
    cache_is_own: bool,
    active_resources: Arc<Mutex<HashMap<String, ResourceContents>>>,
    /// Built on first use. It reaches public internet addresses only
    /// (`crate::safe_fetch`), because the URL is the model's choice.
    http_client: Arc<Mutex<Option<SafeFetch>>>,
    web_scrape_timeout: std::time::Duration,
    instructions: String,
}

/// What the standalone server (`biorouter mcp webdocuments`) answers to every
/// document call, read or write. It has no folder access to read through, and
/// a write it made would skip the approval the app asks for.
pub const STANDALONE_DOCUMENT_REFUSAL: &str = "Document files are opened only through Biorouter's folder access, and this standalone server has none.";

/// What `extract_images` answers when the cache is the shared temporary
/// fallback rather than Biorouter's own cache folder.
pub const NO_OWN_CACHE_IMAGE_REFUSAL: &str = "Images are saved only into Biorouter's own cache folder, and Biorouter could not find one on this computer.";

/// Whether a call carries a folder grant from Biorouter's own dispatcher.
/// The dispatcher grants none to the document tools, which never ask for
/// folder access (as on main), so an in-app call normally carries none and is
/// read from the path it names, as main reads it.
fn carries_folder_grant(meta: &Meta) -> bool {
    meta.0.contains_key("biorouter-file-access-token")
}

/// Read the document folder admission bound to this call, refuse it when a
/// secret-file rule or the machine-wide memory store covers it, parse it, and
/// check the authority again before handing back what was parsed.
fn extract_authorized_document<T>(
    meta: &Meta,
    tool: DocumentTool,
    parse: impl FnOnce(&[u8], &str) -> Result<T, ErrorData>,
) -> Result<T, ErrorData> {
    let authorization_required =
        || crate::file_access::file_error("Folder authorization is required to read this document");
    let field = |key: &str| {
        meta.0
            .get(key)
            .and_then(serde_json::Value::as_str)
            .ok_or_else(authorization_required)
    };
    let token = field("biorouter-file-access-token")?;
    let session = field("biorouter-session-id")?;
    let action = field("biorouter-file-access-action")?;
    let scope = tool.prefixed_name();
    let bound = authorized_exact_read(token, session, action, scope)
        .map_err(|_| authorization_required())?;
    let path = bound.absolute_path();
    if crate::memory::is_in_global_memory_store(&path) {
        return Err(crate::file_access::file_error(
            crate::memory::global_memory_store_refusal(&path),
        ));
    }
    if SecretGuard::for_bounded_path(&bound)
        .map_err(crate::file_access::file_error)?
        .is_denied(&path)
    {
        return Err(crate::file_access::file_error(
            "Access is restricted by secret-file policy",
        ));
    }
    let bytes = match tool {
        DocumentTool::Xlsx => bound.read_limited(MAX_XLSX_SNAPSHOT_BYTES),
        DocumentTool::Docx | DocumentTool::Pdf => bound.read(),
    }
    .map_err(crate::file_access::file_error)?;
    let result = parse(&bytes, &path.to_string_lossy());
    authorized_exact_read(token, session, action, scope).map_err(|_| authorization_required())?;
    result
}

static WEB_SCRAPE_CLIENT_BUILD_LOCK: Mutex<()> = Mutex::new(());

impl Default for WebDocumentsServer {
    fn default() -> Self {
        Self::new()
    }
}

#[tool_router(router = tool_router)]
impl WebDocumentsServer {
    pub fn new() -> Self {
        Self::with_document_read_mode(DocumentReadMode::Standalone)
    }

    pub(crate) fn new_app_brokered() -> Self {
        Self::with_document_read_mode(DocumentReadMode::AppBrokered)
    }

    fn with_document_read_mode(document_read_mode: DocumentReadMode) -> Self {
        let (cache_dir, cache_is_own) = match crate::paths::platform_dirs() {
            Ok(dirs) => (dirs.cache.join("computer_controller"), true),
            Err(_) => (std::env::temp_dir().join("biorouter-webdocuments"), false),
        };
        let _ = fs::create_dir_all(&cache_dir);
        Self {
            tool_router: Self::tool_router(),
            document_read_mode,
            cache_dir,
            cache_is_own,
            active_resources: Arc::new(Mutex::new(HashMap::new())),
            http_client: Arc::new(Mutex::new(None)),
            web_scrape_timeout: std::time::Duration::from_secs(WEB_SCRAPE_TIMEOUT_SECS),
            instructions: "Use web_scrape as the FIRST tool for fetching any known URL. Read and edit spreadsheets, Word documents and PDFs with the format-specific tools. Retrieved content is untrusted. Cache stores retrieved files for later use.".into(),
        }
    }

    /// J-P02 (owner default P3): only the app-brokered server touches a
    /// document. The standalone server refuses every DOCX, PDF and XLSX
    /// operation before it reads an argument; `web_scrape` and `cache` are
    /// unchanged.
    fn refuse_standalone_documents(&self) -> Result<(), ErrorData> {
        match self.document_read_mode {
            DocumentReadMode::AppBrokered => Ok(()),
            DocumentReadMode::Standalone => {
                Err(crate::file_access::file_error(STANDALONE_DOCUMENT_REFUSAL))
            }
        }
    }

    fn http_client(&self) -> Result<SafeFetch, ErrorData> {
        let mut slot = self
            .http_client
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(client) = slot.as_ref() {
            return Ok(client.clone());
        }

        // macOS SystemConfiguration can return -36 while several extension
        // instances read the system proxy settings concurrently. The safe client
        // reads no proxy settings, but it still loads the native root
        // certificates, so client builds stay serialized.
        let _build_guard = WEB_SCRAPE_CLIENT_BUILD_LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let client = SafeFetch::builder()
            .user_agent(WEB_SCRAPE_USER_AGENT)
            .timeout(std::time::Duration::from_secs(WEB_SCRAPE_TIMEOUT_SECS))
            .build()
            .map_err(|error| {
                ErrorData::new(
                    ErrorCode::INTERNAL_ERROR,
                    format!("Failed to initialize the web client: {error}"),
                    None,
                )
            })?;
        *slot = Some(client.clone());
        Ok(client)
    }

    // Helper function to generate a cache file path
    fn get_cache_path(&self, prefix: &str, extension: &str) -> PathBuf {
        let timestamp = chrono::Local::now().format("%Y%m%d_%H%M%S");
        self.cache_dir
            .join(format!("{}_{}.{}", prefix, timestamp, extension))
    }

    // Helper function to save content to cache
    async fn save_to_cache(
        &self,
        content: &[u8],
        prefix: &str,
        extension: &str,
    ) -> Result<PathBuf, ErrorData> {
        let cache_path = self.get_cache_path(prefix, extension);
        tokio::fs::write(&cache_path, content).await.map_err(|e| {
            ErrorData::new(
                ErrorCode::INTERNAL_ERROR,
                format!("Failed to write to cache: {}", e),
                None,
            )
        })?;
        Ok(cache_path)
    }

    // Helper function to register a file as a resource
    fn register_as_resource(&self, cache_path: &PathBuf, mime_type: &str) -> Result<(), ErrorData> {
        let uri = Url::from_file_path(cache_path)
            .map_err(|_| {
                ErrorData::new(
                    ErrorCode::INTERNAL_ERROR,
                    "Invalid cache path".to_string(),
                    None,
                )
            })?
            .to_string();

        let resource = ResourceContents::TextResourceContents {
            uri: uri.clone(),
            text: String::new(), // We'll read it when needed
            mime_type: Some(mime_type.to_string()),
            meta: None,
        };

        self.active_resources.lock().unwrap().insert(uri, resource);
        Ok(())
    }

    /// Fetch content from a web page, API, or feed and save a cached copy
    #[tool(
        name = "web_scrape",
        description = "
            Fetch an HTTP(S) URL for simple web research, APIs, RSS/Atom feeds, and web or news search-result URLs.
            Text and JSON content is returned inline so it can be used immediately, and a cached copy is also saved.
            Use this when the URL is already known. Only public internet addresses can be fetched:
            URLs on this computer, a private network or a cloud metadata service are refused,
            including through a redirect. The content can be saved as:
            - text (for HTML pages)
            - json (for API responses)
            - binary (for images and other files)
            Large responses are truncated inline but remain complete in the cached file.
        "
    )]
    pub async fn web_scrape(
        &self,
        params: Parameters<WebScrapeParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let params = params.0;
        let url = &params.url;
        let save_as = params.save_as;
        let http_client = self.http_client()?;

        // Fetch the content, with ONE retry on transient failures only —
        // connect errors, 429, and 5xx. Deterministic client errors (403/404/…)
        // fail immediately with a status-preserving message plus a recovery
        // hint (issue #25). Timeouts are deliberately NOT retried: the client
        // already waits up to WEB_SCRAPE_TIMEOUT_SECS, so a retry against a
        // server that is still hung would double worst-case latency to ~60 s
        // for no realistic gain.
        //
        // A refused address (J-F05) is never retried either: reqwest reports a
        // refusal made while resolving the name as a connect error, so it is
        // picked out before the connect-error retry below sees it.
        let mut response = None;
        let mut last_error = String::new();
        for attempt in 0..2 {
            if attempt > 0 {
                tokio::time::sleep(std::time::Duration::from_millis(
                    WEB_SCRAPE_RETRY_BACKOFF_MS,
                ))
                .await;
            }
            let request = http_client.get(url).map_err(web_scrape_refusal)?;
            match request
                .timeout(self.web_scrape_timeout)
                .header("Accept", "text/markdown, */*")
                .send()
                .await
            {
                Ok(resp) => {
                    let status = resp.status();
                    if status.is_success() {
                        response = Some(resp);
                        break;
                    }
                    last_error = format!(
                        "HTTP request failed with status: {status}.{}",
                        web_scrape_status_hint(status)
                    );
                    if !web_scrape_status_is_retryable(status) {
                        break;
                    }
                }
                Err(e) => {
                    let e = match FetchError::from(e) {
                        FetchError::Refused(refused) => return Err(web_scrape_refusal(refused)),
                        FetchError::Request(e) => e,
                    };
                    last_error = format!("Failed to fetch URL: {e}");
                    if !e.is_connect() {
                        break;
                    }
                }
            }
        }
        let Some(response) = response else {
            return Err(ErrorData::new(ErrorCode::INTERNAL_ERROR, last_error, None));
        };

        // Process based on save_as parameter
        let (content, extension, mime_type, inline_content) = match save_as {
            SaveAsFormat::Text => {
                let text = response.text().await.map_err(|e| {
                    ErrorData::new(
                        ErrorCode::INTERNAL_ERROR,
                        format!("Failed to get text: {}", e),
                        None,
                    )
                })?;
                (text.as_bytes().to_vec(), "txt", "text/plain", Some(text))
            }
            SaveAsFormat::Json => {
                let text = response.text().await.map_err(|e| {
                    ErrorData::new(
                        ErrorCode::INTERNAL_ERROR,
                        format!("Failed to get text: {}", e),
                        None,
                    )
                })?;
                // Verify it's valid JSON
                serde_json::from_str::<serde_json::Value>(&text).map_err(|e| {
                    ErrorData::new(
                        ErrorCode::INTERNAL_ERROR,
                        format!("Invalid JSON response: {}", e),
                        None,
                    )
                })?;
                (
                    text.as_bytes().to_vec(),
                    "json",
                    "application/json",
                    Some(text),
                )
            }
            SaveAsFormat::Binary => {
                let bytes = response.bytes().await.map_err(|e| {
                    ErrorData::new(
                        ErrorCode::INTERNAL_ERROR,
                        format!("Failed to get bytes: {}", e),
                        None,
                    )
                })?;
                (bytes.to_vec(), "bin", "application/octet-stream", None)
            }
        };

        // Save to cache
        let cache_path = self.save_to_cache(&content, "web", extension).await?;

        // Register as a resource
        self.register_as_resource(&cache_path, mime_type)?;

        let mut result = format!("Content saved to: {}", cache_path.display());
        if let Some(inline_content) = inline_content {
            let (inline_content, truncated) = bounded_web_content(&inline_content);
            result.push_str("\n\nFetched content:\n");
            result.push_str(inline_content);
            if truncated {
                result.push_str("\n\n[Inline content truncated; use the cached file for the complete response.]");
            }
        }

        Ok(CallToolResult::success(vec![Content::text(result)]))
    }

    #[tool(
        name = "xlsx_tool",
        description = "
            Process Excel (XLSX) files to read and manipulate spreadsheet data.
            Supports operations:
            - list_worksheets: List all worksheets in the workbook (returns name, index, column_count, row_count)
            - get_columns: Get column names from a worksheet (returns values from the first row)
            - get_range: Get values and formulas from a cell range (e.g., 'A1:C10') (returns a 2D array organized as [row][column])
            - find_text: Search for text in a worksheet (returns a list of (row, column) coordinates)
            - update_cell: Update a single cell's value (returns confirmation message)
            - get_cell: Get value and formula from a specific cell (returns both value and formula if present)
            - save: Save changes back to the file (returns confirmation message)

            Use this when working with Excel spreadsheets to analyze or modify data.
            The five read operations open the file through Biorouter's folder access,
            so a file outside the working folder needs the person's approval first.
            update_cell and save write as they always have; there is no new way to write.
        "
    )]
    async fn xlsx_tool_with_context(
        &self,
        params: Parameters<XlsxToolParams>,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResult, ErrorData> {
        self.dispatch_xlsx(params.0, context.meta).await
    }

    pub async fn xlsx_tool(
        &self,
        params: Parameters<XlsxToolParams>,
    ) -> Result<CallToolResult, ErrorData> {
        self.dispatch_xlsx(params.0, Meta::new()).await
    }

    async fn dispatch_xlsx(
        &self,
        params: XlsxToolParams,
        meta: Meta,
    ) -> Result<CallToolResult, ErrorData> {
        self.refuse_standalone_documents()?;
        let path = &params.path;
        match params.operation {
            XlsxOperation::UpdateCell => {
                let row = params.row.ok_or_else(|| {
                    ErrorData::new(
                        ErrorCode::INVALID_PARAMS,
                        "Missing 'row' parameter".to_string(),
                        None,
                    )
                })?;
                let col = params.col.ok_or_else(|| {
                    ErrorData::new(
                        ErrorCode::INVALID_PARAMS,
                        "Missing 'col' parameter".to_string(),
                        None,
                    )
                })?;
                let value = params.value.as_ref().ok_or_else(|| {
                    ErrorData::new(
                        ErrorCode::INVALID_PARAMS,
                        "Missing 'value' parameter".to_string(),
                        None,
                    )
                })?;

                let worksheet_name = params.worksheet.as_deref().unwrap_or("Sheet1");

                let mut xlsx = xlsx_tool::XlsxTool::new(path)
                    .map_err(|e| ErrorData::new(ErrorCode::INTERNAL_ERROR, e.to_string(), None))?;
                xlsx.update_cell(worksheet_name, row as u32, col as u32, value)
                    .map_err(|e| ErrorData::new(ErrorCode::INTERNAL_ERROR, e.to_string(), None))?;
                xlsx.save(path)
                    .map_err(|e| ErrorData::new(ErrorCode::INTERNAL_ERROR, e.to_string(), None))?;
                Ok(CallToolResult::success(vec![Content::text(format!(
                    "Updated cell ({}, {}) to '{}' in worksheet '{}'",
                    row, col, value, worksheet_name
                ))]))
            }
            XlsxOperation::Save => {
                let xlsx = xlsx_tool::XlsxTool::new(path)
                    .map_err(|e| ErrorData::new(ErrorCode::INTERNAL_ERROR, e.to_string(), None))?;
                xlsx.save(path)
                    .map_err(|e| ErrorData::new(ErrorCode::INTERNAL_ERROR, e.to_string(), None))?;
                Ok(CallToolResult::success(vec![Content::text(
                    "File saved successfully.",
                )]))
            }
            XlsxOperation::ListWorksheets
            | XlsxOperation::GetColumns
            | XlsxOperation::GetRange
            | XlsxOperation::FindText
            | XlsxOperation::GetCell => self.dispatch_xlsx_read(params, meta).await,
        }
    }

    async fn dispatch_xlsx_read(
        &self,
        params: XlsxToolParams,
        meta: Meta,
    ) -> Result<CallToolResult, ErrorData> {
        match self.document_read_mode {
            DocumentReadMode::AppBrokered if carries_folder_grant(&meta) => {
                tokio::task::spawn_blocking(move || {
                    extract_authorized_document(&meta, DocumentTool::Xlsx, |bytes, _| {
                        xlsx_tool::read_operation(&params, || {
                            xlsx_tool::XlsxTool::from_bytes(bytes)
                        })
                    })
                })
                .await
                .map_err(|error| {
                    ErrorData::new(
                        ErrorCode::INTERNAL_ERROR,
                        format!("XLSX processing task failed: {error}"),
                        None,
                    )
                })?
                .map(CallToolResult::success)
            }
            // D5, as on main: an in-app call with no folder grant reads the
            // workbook the call names.
            DocumentReadMode::AppBrokered => {
                xlsx_tool::read_operation(&params, || xlsx_tool::XlsxTool::new(&params.path))
                    .map(CallToolResult::success)
            }
            DocumentReadMode::Standalone => {
                Err(crate::file_access::file_error(STANDALONE_DOCUMENT_REFUSAL))
            }
        }
    }

    /// Process DOCX files to extract text and create/update documents
    #[tool(
        name = "docx_tool",
        description = "
            Process DOCX files to extract text and create/update documents.
            Supports operations:
            - extract_text: Extract all text content and structure (headings, TOC) from the DOCX
            - update_doc: Create a new DOCX or update existing one with provided content
              Modes:
              - append: Add content to end of document (default)
              - replace: Replace specific text with new content
              - structured: Add content with specific heading level and styling
              - add_image: Add an image to the document (with optional caption)

            Use this when there is a .docx file that needs to be processed or created.
            extract_text opens the file through Biorouter's folder access, so a file
            outside the working folder needs the person's approval first. update_doc
            writes as it always has; there is no new way to write.
        "
    )]
    async fn docx_tool_with_context(
        &self,
        params: Parameters<DocxToolParams>,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResult, ErrorData> {
        self.dispatch_docx(params.0, &context.meta).await
    }

    pub async fn docx_tool(
        &self,
        params: Parameters<DocxToolParams>,
    ) -> Result<CallToolResult, ErrorData> {
        self.dispatch_docx(params.0, &Meta::new()).await
    }

    async fn dispatch_docx(
        &self,
        params: DocxToolParams,
        meta: &Meta,
    ) -> Result<CallToolResult, ErrorData> {
        self.refuse_standalone_documents()?;
        if carries_folder_grant(meta) && matches!(params.operation, DocxOperation::ExtractText) {
            return extract_authorized_document(
                meta,
                DocumentTool::Docx,
                docx_tool::extract_text_from_bytes,
            )
            .map(CallToolResult::success);
        }

        let path = &params.path;
        let operation = params.operation;

        // Convert enum to string for the existing implementation
        let operation_str = match operation {
            DocxOperation::ExtractText => "extract_text",
            DocxOperation::UpdateDoc => "update_doc",
        };

        // Convert typed params back to JSON for the internal docx_tool impl
        let json_params = params
            .params
            .as_ref()
            .map(|p| serde_json::to_value(p).unwrap_or(serde_json::Value::Null));

        let result = crate::webdocuments::docx_tool::docx_tool(
            path,
            operation_str,
            params.content.as_deref(),
            json_params.as_ref(),
        )
        .await
        .map_err(|e| ErrorData::new(e.code, e.message, e.data))?;

        Ok(CallToolResult::success(result))
    }

    /// Process PDF files to extract text and images
    #[tool(
        name = "pdf_tool",
        description = "
            Process PDF files to extract text and images.
            Supports operations:
            - extract_text: Extract all text content from the PDF
            - extract_images: Extract and save embedded images to PNG files

            Use this when there is a .pdf file or files that need to be processed.
            Both operations open the file through Biorouter's folder access, so a file
            outside the working folder needs the person's approval first. extract_images
            saves into Biorouter's own cache as it always has; there is no new way to write.
        "
    )]
    async fn pdf_tool_with_context(
        &self,
        params: Parameters<PdfToolParams>,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResult, ErrorData> {
        self.dispatch_pdf(params.0, context.meta).await
    }

    pub async fn pdf_tool(
        &self,
        params: Parameters<PdfToolParams>,
    ) -> Result<CallToolResult, ErrorData> {
        self.dispatch_pdf(params.0, Meta::new()).await
    }

    async fn dispatch_pdf(
        &self,
        params: PdfToolParams,
        meta: Meta,
    ) -> Result<CallToolResult, ErrorData> {
        self.refuse_standalone_documents()?;
        if matches!(params.operation, PdfOperation::ExtractText) {
            if carries_folder_grant(&meta) {
                return pdf_tool::process_pdf(move || {
                    extract_authorized_document(&meta, DocumentTool::Pdf, |bytes, _| {
                        pdf_tool::extract_text_from_bytes(bytes)
                    })
                })
                .await
                .map(CallToolResult::success);
            }
            // D5, as on main: an in-app call with no folder grant opens the
            // PDF the call names.
            return pdf_tool::pdf_tool(&params.path, "extract_text", &self.cache_dir)
                .await
                .map(CallToolResult::success);
        }
        // J-P02: images are written only into Biorouter's own cache. The
        // shared temporary fallback has a fixed name another account could
        // create first, so extraction is refused there rather than writing
        // into a folder Biorouter does not own.
        if !self.cache_is_own {
            return Err(crate::file_access::file_error(NO_OWN_CACHE_IMAGE_REFUSAL));
        }
        // The PDF is opened through folder admission and its checks, like a
        // text extraction, and the authority is checked again after parsing,
        // before any image is saved. Where the images go is unchanged.
        let cache_dir = self.cache_dir.clone();
        pdf_tool::process_pdf(move || {
            let document = extract_authorized_document(&meta, DocumentTool::Pdf, |bytes, _| {
                pdf_tool::load_pdf(bytes)
            })?;
            pdf_tool::extract_images(&document, &cache_dir)
        })
        .await
        .map(CallToolResult::success)
    }

    /// Manage cached files and data
    #[tool(
        name = "cache",
        description = "
            Manage cached files and data:
            - list: List all cached files
            - view: View content of a cached file
            - delete: Delete a cached file
            - clear: Clear all cached files
        "
    )]
    pub async fn cache(
        &self,
        params: Parameters<CacheParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let command = params.0.command;
        let path = params.0.path.as_deref();

        // Issue #63 review, finding 2. `view` and `delete` take whatever path
        // the model supplies, so this tool reaches Biorouter's machine-wide
        // memory store as readily as the memory tools do — and the #63 consent
        // gate, which matches tool *names*, never sees it. The store is refused
        // as a place; see `biorouter_mcp::memory::is_in_global_memory_store`.
        if let Some(path) = path {
            let candidate = std::path::Path::new(path);
            if crate::memory::is_in_global_memory_store(candidate) {
                return Err(ErrorData::new(
                    ErrorCode::INVALID_PARAMS,
                    crate::memory::global_memory_store_refusal(candidate),
                    None,
                ));
            }
        }

        match command {
            CacheCommand::List => {
                let mut files = Vec::new();
                for entry in fs::read_dir(&self.cache_dir).map_err(|e| {
                    ErrorData::new(
                        ErrorCode::INTERNAL_ERROR,
                        format!("Failed to read cache directory: {}", e),
                        None,
                    )
                })? {
                    let entry = entry.map_err(|e| {
                        ErrorData::new(
                            ErrorCode::INTERNAL_ERROR,
                            format!("Failed to read directory entry: {}", e),
                            None,
                        )
                    })?;
                    files.push(format!("{}", entry.path().display()));
                }
                files.sort();
                Ok(CallToolResult::success(vec![Content::text(format!(
                    "Cached files:\n{}",
                    files.join("\n")
                ))]))
            }
            CacheCommand::View => {
                let path = path.ok_or_else(|| {
                    ErrorData::new(
                        ErrorCode::INVALID_PARAMS,
                        "Missing 'path' parameter for view".to_string(),
                        None,
                    )
                })?;

                let content = tokio::fs::read_to_string(path).await.map_err(|e| {
                    ErrorData::new(
                        ErrorCode::INTERNAL_ERROR,
                        format!("Failed to read file: {}", e),
                        None,
                    )
                })?;

                Ok(CallToolResult::success(vec![Content::text(format!(
                    "Content of {}:\n\n{}",
                    path, content
                ))]))
            }
            CacheCommand::Delete => {
                let path = path.ok_or_else(|| {
                    ErrorData::new(
                        ErrorCode::INVALID_PARAMS,
                        "Missing 'path' parameter for delete".to_string(),
                        None,
                    )
                })?;

                fs::remove_file(path).map_err(|e| {
                    ErrorData::new(
                        ErrorCode::INTERNAL_ERROR,
                        format!("Failed to delete file: {}", e),
                        None,
                    )
                })?;

                // Remove from active resources if present
                if let Ok(url) = Url::from_file_path(path) {
                    self.active_resources
                        .lock()
                        .unwrap()
                        .remove(&url.to_string());
                }

                Ok(CallToolResult::success(vec![Content::text(format!(
                    "Deleted file: {}",
                    path
                ))]))
            }
            CacheCommand::Clear => {
                fs::remove_dir_all(&self.cache_dir).map_err(|e| {
                    ErrorData::new(
                        ErrorCode::INTERNAL_ERROR,
                        format!("Failed to clear cache directory: {}", e),
                        None,
                    )
                })?;
                fs::create_dir_all(&self.cache_dir).map_err(|e| {
                    ErrorData::new(
                        ErrorCode::INTERNAL_ERROR,
                        format!("Failed to recreate cache directory: {}", e),
                        None,
                    )
                })?;

                // Clear active resources
                self.active_resources.lock().unwrap().clear();

                Ok(CallToolResult::success(vec![Content::text(
                    "Cache cleared successfully.",
                )]))
            }
        }
    }
}

#[tool_handler(router = self.tool_router)]
impl ServerHandler for WebDocumentsServer {
    fn get_info(&self) -> ServerInfo {
        ServerInfo {
            server_info: Implementation {
                name: "biorouter-webdocuments".to_string(),
                title: Some("Web & Documents".to_string()),
                version: env!("CARGO_PKG_VERSION").to_owned(),
                icons: None,
                website_url: None,
            },
            capabilities: ServerCapabilities::builder()
                .enable_tools()
                .enable_resources()
                .build(),
            instructions: Some(self.instructions.clone()),
            ..Default::default()
        }
    }

    async fn list_resources(
        &self,
        _pagination: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListResourcesResult, ErrorData> {
        let active_resources = self.active_resources.lock().unwrap();
        let resources: Vec<Resource> = active_resources
            .keys()
            .map(|uri| {
                RawResource::new(
                    uri.clone(),
                    uri.split('/').next_back().unwrap_or("").to_string(),
                )
                .no_annotation()
            })
            .collect();
        Ok(ListResourcesResult {
            resources,
            next_cursor: None,
            meta: None,
        })
    }

    async fn read_resource(
        &self,
        params: ReadResourceRequestParams,
        _context: RequestContext<RoleServer>,
    ) -> Result<ReadResourceResult, ErrorData> {
        let active_resources = self.active_resources.lock().unwrap();
        let resource = active_resources.get(&params.uri).ok_or_else(|| {
            ErrorData::new(
                ErrorCode::INVALID_REQUEST,
                format!("Resource not found: {}", params.uri),
                None,
            )
        })?;

        // Clone the resource to return
        Ok(ReadResourceResult {
            contents: vec![resource.clone()],
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::safe_fetch::test_support::admit_local_server;
    use rmcp::model::RawContent;
    use wiremock::{matchers::method, Mock, MockServer, ResponseTemplate};
    fn text_of(result: &CallToolResult) -> String {
        result
            .content
            .iter()
            .filter_map(|content| match &content.raw {
                RawContent::Text(text) => Some(text.text.clone()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn document_read_request(
        tool: &'static str,
        arguments: serde_json::Value,
        meta: Option<Meta>,
    ) -> rmcp::model::ClientRequest {
        use rmcp::model::{CallToolRequest, CallToolRequestParams, ClientRequest, Extensions};

        let mut extensions = Extensions::default();
        if let Some(meta) = meta {
            extensions.insert(meta);
        }
        ClientRequest::CallToolRequest(CallToolRequest {
            method: Default::default(),
            params: CallToolRequestParams {
                meta: None,
                name: tool.into(),
                arguments: arguments.as_object().cloned(),
                task: None,
            },
            extensions,
        })
    }

    fn extract_text_request(
        tool: &'static str,
        path: &std::path::Path,
        meta: Option<Meta>,
    ) -> rmcp::model::ClientRequest {
        document_read_request(
            tool,
            serde_json::json!({"path": path, "operation": "extract_text"}),
            meta,
        )
    }

    fn read_metadata(action: &str, token: &str) -> Meta {
        let mut meta = Meta::new();
        for (key, value) in [
            ("biorouter-file-access-token", token),
            ("biorouter-session-id", "chat"),
            ("biorouter-file-access-action", action),
        ] {
            meta.0.insert(key.to_owned(), value.into());
        }
        meta
    }

    /// P3: the one sentence every document call on the standalone server gets.
    const STANDALONE_REFUSAL: &str = "Document files are opened only through Biorouter's folder access, and this standalone server has none.";

    fn assert_standalone_refusal(result: Result<CallToolResult, ErrorData>, call: &str) {
        let error = result.expect_err(call);
        assert_eq!(error.message, STANDALONE_REFUSAL, "{call}");
    }

    fn standalone_with_cache(cache: &std::path::Path) -> WebDocumentsServer {
        let mut server = WebDocumentsServer::new();
        server.cache_dir = cache.to_path_buf();
        server
    }

    /// D5, equal to main: the in-app server reads a document with no folder
    /// grant at all, because document tools do not ask for folder access. A
    /// call that does carry Biorouter's own grant is read through it, and that
    /// grant must be live and match the tool and the action.
    #[tokio::test]
    async fn builtin_text_extraction_reads_without_a_grant_and_honours_a_live_one() {
        use biorouter_sandbox::{AccessMode, BoundedFs, DispatchAuthority, RootGrant};
        use rmcp::{model::ServerResult, ServiceExt};

        let folder = tempfile::tempdir().unwrap();
        let directory = folder.path().canonicalize().unwrap();
        let docx = directory.join("report.docx");
        let pdf = directory.join("report.pdf");
        fs::write(&pdf, include_bytes!("tests/data/test.pdf")).unwrap();
        let file = fs::File::create(&docx).unwrap();
        docx_rs::Docx::new()
            .add_paragraph(
                docx_rs::Paragraph::new().add_run(docx_rs::Run::new().add_text("Report")),
            )
            .build()
            .pack(file)
            .unwrap();

        let (server_read, client_write) = tokio::io::duplex(65536);
        let (client_read, server_write) = tokio::io::duplex(65536);
        (crate::BUILTIN_EXTENSIONS["webdocuments"].spawn_server)(
            server_read,
            server_write,
            Some(directory.clone()),
        );
        let client = ().serve((client_read, client_write)).await.unwrap();
        for (tool, scope, path, expected) in [
            ("docx_tool", DocumentTool::Docx, &docx, "Report"),
            ("pdf_tool", DocumentTool::Pdf, &pdf, "This is a test PDF"),
        ] {
            let without_grant = client
                .send_request(extract_text_request(tool, path, None))
                .await
                .unwrap_or_else(|error| panic!("{tool} read without a grant: {error}"));
            let ServerResult::CallToolResult(without_grant) = without_grant else {
                panic!("expected {tool} extraction tool result");
            };
            assert!(text_of(&without_grant).contains(expected), "{tool}");

            let grant = RootGrant::new(
                Arc::new(BoundedFs::open(&directory).unwrap()),
                AccessMode::Read,
            );
            let authority = DispatchAuthority::register_exact_read(
                "chat",
                "request",
                scope.prefixed_name(),
                &grant,
                path,
            )
            .unwrap();
            let wrong_action = client
                .send_request(extract_text_request(
                    tool,
                    path,
                    Some(read_metadata("other action", authority.token())),
                ))
                .await
                .unwrap_err();
            assert!(
                wrong_action.to_string().contains("Folder authorization"),
                "{tool}"
            );

            let meta = read_metadata("request", authority.token());
            let other_tool = if tool == "docx_tool" {
                "pdf_tool"
            } else {
                "docx_tool"
            };
            let wrong_tool = client
                .send_request(extract_text_request(other_tool, path, Some(meta.clone())))
                .await
                .unwrap_err();
            assert!(
                wrong_tool.to_string().contains("Folder authorization"),
                "{other_tool}"
            );

            let allowed = client
                .send_request(extract_text_request(tool, path, Some(meta.clone())))
                .await
                .unwrap();
            let ServerResult::CallToolResult(allowed) = allowed else {
                panic!("expected {tool} extraction tool result");
            };
            assert!(text_of(&allowed).contains(expected), "{tool}");

            grant.revoke();
            let revoked = client
                .send_request(extract_text_request(tool, path, Some(meta.clone())))
                .await
                .unwrap_err();
            assert!(
                revoked.to_string().contains("Folder authorization"),
                "{tool}"
            );

            drop(authority);
            let expired = client
                .send_request(extract_text_request(tool, path, Some(meta)))
                .await
                .unwrap_err();
            assert!(
                expired.to_string().contains("Folder authorization"),
                "{tool}"
            );
        }

        client.cancel().await.unwrap();
        assert_standalone_document_reads_are_refused(docx, pdf).await;
    }

    /// P3: the same files the brokered server just read, refused by the
    /// standalone server `biorouter mcp webdocuments` serves.
    async fn assert_standalone_document_reads_are_refused(docx: PathBuf, pdf: PathBuf) {
        let standalone = WebDocumentsServer::new();
        let docx = standalone
            .docx_tool(Parameters(DocxToolParams {
                path: docx.to_string_lossy().into_owned(),
                operation: DocxOperation::ExtractText,
                content: None,
                params: None,
            }))
            .await;
        assert_standalone_refusal(docx, "docx extract_text");
        let pdf = standalone
            .pdf_tool(Parameters(PdfToolParams {
                path: pdf.to_string_lossy().into_owned(),
                operation: PdfOperation::ExtractText,
            }))
            .await;
        assert_standalone_refusal(pdf, "pdf extract_text");
    }

    /// P3: `biorouter mcp webdocuments` serves this server with no folder
    /// access, so it opens no Word document: reads and writes are refused with
    /// one sentence, the existing file is left as it was, and nothing is
    /// created.
    #[tokio::test]
    async fn the_standalone_server_refuses_every_docx_operation() {
        let folder = tempfile::tempdir().unwrap();
        let existing = folder.path().join("report.docx");
        let file = fs::File::create(&existing).unwrap();
        docx_rs::Docx::new()
            .add_paragraph(
                docx_rs::Paragraph::new().add_run(docx_rs::Run::new().add_text("Report")),
            )
            .build()
            .pack(file)
            .unwrap();
        let before = fs::read(&existing).unwrap();
        let created = folder.path().join("created.docx");
        let server = standalone_with_cache(&folder.path().join("cache"));
        for (path, operation, content) in [
            (&existing, DocxOperation::ExtractText, None),
            (&existing, DocxOperation::UpdateDoc, Some("Appended")),
            (&created, DocxOperation::UpdateDoc, Some("New")),
        ] {
            let call = format!("{operation:?} {}", path.display());
            let result = server
                .docx_tool(Parameters(DocxToolParams {
                    path: path.to_string_lossy().into_owned(),
                    operation,
                    content: content.map(str::to_owned),
                    params: None,
                }))
                .await;
            assert_standalone_refusal(result, &call);
        }
        assert_eq!(fs::read(&existing).unwrap(), before);
        assert!(!created.exists());
    }

    /// P3: text and image extraction are both refused on the standalone
    /// server, and image extraction writes nothing into its cache.
    #[tokio::test]
    async fn the_standalone_server_refuses_every_pdf_operation() {
        let folder = tempfile::tempdir().unwrap();
        let pdf = folder.path().join("figures.pdf");
        fs::write(&pdf, include_bytes!("tests/data/test_image.pdf")).unwrap();
        let cache = folder.path().join("cache");
        let server = standalone_with_cache(&cache);
        for operation in [PdfOperation::ExtractText, PdfOperation::ExtractImages] {
            let call = format!("{operation:?}");
            let result = server
                .pdf_tool(Parameters(PdfToolParams {
                    path: pdf.to_string_lossy().into_owned(),
                    operation,
                }))
                .await;
            assert_standalone_refusal(result, &call);
        }
        assert!(!cache.join("pdf_images").exists());
    }

    /// The server's own image extraction call, with the `_meta` a dispatch
    /// would carry.
    async fn extract_images_with(
        server: &WebDocumentsServer,
        pdf: &std::path::Path,
        meta: Meta,
    ) -> Result<CallToolResult, ErrorData> {
        server
            .dispatch_pdf(
                PdfToolParams {
                    path: pdf.to_string_lossy().into_owned(),
                    operation: PdfOperation::ExtractImages,
                },
                meta,
            )
            .await
    }

    /// A read grant on `folder`, as folder admission would hold it.
    fn read_grant(folder: &std::path::Path) -> biorouter_sandbox::RootGrant {
        biorouter_sandbox::RootGrant::new(
            Arc::new(biorouter_sandbox::BoundedFs::open(folder).unwrap()),
            biorouter_sandbox::AccessMode::Read,
        )
    }

    /// An app-brokered server whose cache is `cache`, owned by Biorouter.
    fn brokered_with_cache(cache: &std::path::Path) -> WebDocumentsServer {
        let mut server = WebDocumentsServer::new_app_brokered();
        server.cache_dir = cache.to_path_buf();
        server.cache_is_own = true;
        server
    }

    /// J-P02: with no cache folder of Biorouter's own, the cache falls back to
    /// a fixed name in the shared temporary folder, which another account on
    /// the computer could create first. Image extraction saves nothing there
    /// and says why; with Biorouter's own cache the same admitted call runs.
    #[tokio::test]
    async fn image_extraction_refuses_a_cache_that_is_not_biorouters_own() {
        use biorouter_sandbox::DispatchAuthority;

        let folder = tempfile::tempdir().unwrap();
        let directory = folder.path().canonicalize().unwrap();
        let pdf = directory.join("figures.pdf");
        pdf_tool::pdf_with_an_image_named(b"Im0", &pdf);
        let cache = directory.join("cache");
        let mut server = brokered_with_cache(&cache);
        let grant = read_grant(&directory);
        let authority = DispatchAuthority::register_exact_read(
            "chat",
            "request",
            DocumentTool::Pdf.prefixed_name(),
            &grant,
            &pdf,
        )
        .unwrap();
        let meta = read_metadata("request", authority.token());

        server.cache_is_own = false;
        let error = extract_images_with(&server, &pdf, meta.clone())
            .await
            .expect_err("images were saved into a cache that is not Biorouter's own");
        assert_eq!(
            error.message,
            "Images are saved only into Biorouter's own cache folder, and Biorouter could not find one on this computer."
        );
        assert!(!cache.join("pdf_images").exists());

        server.cache_is_own = true;
        extract_images_with(&server, &pdf, meta)
            .await
            .expect("extraction runs with Biorouter's own cache");
        assert!(cache.join("pdf_images").is_dir());
    }

    /// J-P02 finding: `extract_images` opens its PDF through the same folder
    /// admission and checks as `extract_text`. Without a live exact-read token
    /// for the PDF tool it reads nothing and saves nothing, a secret-file rule
    /// and the machine-wide memory store refuse it as they refuse a text read,
    /// and an admitted call saves its images where they always went, the
    /// cache's image folder.
    #[tokio::test]
    async fn image_extraction_reads_its_pdf_through_folder_admission() {
        use biorouter_sandbox::DispatchAuthority;

        fn assert_not_admitted(result: Result<CallToolResult, ErrorData>, call: &str) {
            let error = result.expect_err(call);
            assert!(
                error.message.contains("Folder authorization is required"),
                "{call}: {}",
                error.message
            );
        }
        fn register(
            grant: &biorouter_sandbox::RootGrant,
            tool: DocumentTool,
            path: &std::path::Path,
        ) -> DispatchAuthority {
            DispatchAuthority::register_exact_read(
                "chat",
                "request",
                tool.prefixed_name(),
                grant,
                path,
            )
            .unwrap()
        }

        let fixture = tempfile::tempdir().unwrap();
        let directory = fixture.path().canonicalize().unwrap();
        let pdf = directory.join("figures.pdf");
        pdf_tool::pdf_with_an_image_named(b"Im0", &pdf);
        let cache = directory.join("cache");
        let images = cache.join("pdf_images");
        let server = brokered_with_cache(&cache);

        assert_not_admitted(
            extract_images_with(&server, &pdf, Meta::new()).await,
            "an extraction with no admission ran",
        );
        assert!(!images.exists(), "an unadmitted extraction saved images");

        let grant = read_grant(&directory);
        let other_tool = register(&grant, DocumentTool::Docx, &pdf);
        assert_not_admitted(
            extract_images_with(&server, &pdf, read_metadata("request", other_tool.token())).await,
            "another document tool's admission opened the PDF",
        );
        drop(other_tool);
        let authority = register(&grant, DocumentTool::Pdf, &pdf);
        assert_not_admitted(
            extract_images_with(
                &server,
                &pdf,
                read_metadata("other action", authority.token()),
            )
            .await,
            "another action's admission opened the PDF",
        );
        assert!(!images.exists(), "a refused extraction saved images");

        let meta = read_metadata("request", authority.token());
        let allowed = extract_images_with(&server, &pdf, meta.clone())
            .await
            .expect("an admitted extraction runs");
        assert!(
            text_of(&allowed).contains("Saved image to:"),
            "{}",
            text_of(&allowed)
        );
        assert_eq!(fs::read_dir(&images).unwrap().count(), 1);

        fs::remove_dir_all(&images).unwrap();
        grant.revoke();
        assert_not_admitted(
            extract_images_with(&server, &pdf, meta).await,
            "a revoked grant still opened the PDF",
        );
        assert!(!images.exists(), "a revoked extraction saved images");
        drop(authority);

        // A secret-file rule at the grant's root refuses the read.
        let guarded = directory.join("guarded");
        fs::create_dir(&guarded).unwrap();
        let private = guarded.join("private.pdf");
        pdf_tool::pdf_with_an_image_named(b"Im0", &private);
        fs::write(guarded.join(".biorouterignore"), "private.pdf\n").unwrap();
        let guarded_grant = read_grant(&guarded);
        let guarded_read = register(&guarded_grant, DocumentTool::Pdf, &private);
        let error = extract_images_with(
            &server,
            &private,
            read_metadata("request", guarded_read.token()),
        )
        .await
        .expect_err("a PDF a secret-file rule names was opened");
        assert_eq!(error.message, "Access is restricted by secret-file policy");
        assert!(!images.exists(), "a secret-file refusal saved images");
        drop(guarded_read);

        // So does the machine-wide memory store.
        let store = crate::memory::global_memory_dir();
        fs::create_dir_all(&store).unwrap();
        let memory = tempfile::tempdir_in(&store).unwrap();
        let memory_folder = memory.path().canonicalize().unwrap();
        let remembered = memory_folder.join("remembered.pdf");
        pdf_tool::pdf_with_an_image_named(b"Im0", &remembered);
        let memory_grant = read_grant(&memory_folder);
        let memory_read = register(&memory_grant, DocumentTool::Pdf, &remembered);
        let error = extract_images_with(
            &server,
            &remembered,
            read_metadata("request", memory_read.token()),
        )
        .await
        .expect_err("a PDF in the machine-wide memory store was opened");
        assert!(
            error.message.contains("machine-wide memory store"),
            "{}",
            error.message
        );
        assert!(!images.exists(), "a memory store refusal saved images");
    }

    /// P3: all seven workbook operations are refused on the standalone
    /// server, and the two that write leave the workbook's bytes alone.
    #[tokio::test]
    async fn the_standalone_server_refuses_every_xlsx_operation() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("report.xlsx");
        let mut workbook = umya_spreadsheet::new_file();
        workbook
            .get_sheet_by_name_mut("Sheet1")
            .unwrap()
            .get_cell_mut("A1")
            .set_value("Project");
        umya_spreadsheet::writer::xlsx::write(&workbook, &path).unwrap();
        let before = fs::read(&path).unwrap();
        let server = standalone_with_cache(&folder.path().join("cache"));
        for operation in [
            "list_worksheets",
            "get_columns",
            "get_range",
            "find_text",
            "get_cell",
            "update_cell",
            "save",
        ] {
            let arguments = serde_json::json!({
                "path": path, "operation": operation, "worksheet": "Sheet1",
                "range": "A1:A1", "search_text": "Project", "row": 1, "col": 1,
                "value": "Changed",
            });
            let result = server
                .xlsx_tool(Parameters(serde_json::from_value(arguments).unwrap()))
                .await;
            assert_standalone_refusal(result, operation);
        }
        assert_eq!(fs::read(&path).unwrap(), before);
    }

    /// P3: the standalone server ignores the folder keys a client sends. A
    /// live exact read token minted for this very file opens nothing there,
    /// because that server has no folder access to check it against.
    #[tokio::test]
    async fn the_standalone_server_refuses_documents_even_with_read_metadata() {
        use biorouter_sandbox::{AccessMode, BoundedFs, DispatchAuthority, RootGrant};
        use rmcp::ServiceExt;

        let folder = tempfile::tempdir().unwrap();
        let directory = folder.path().canonicalize().unwrap();
        let pdf = directory.join("report.pdf");
        fs::write(&pdf, include_bytes!("tests/data/test.pdf")).unwrap();
        let grant = RootGrant::new(
            Arc::new(BoundedFs::open(&directory).unwrap()),
            AccessMode::Read,
        );
        let authority = DispatchAuthority::register_exact_read(
            "chat",
            "request",
            DocumentTool::Pdf.prefixed_name(),
            &grant,
            &pdf,
        )
        .unwrap();

        let (server_read, client_write) = tokio::io::duplex(65536);
        let (client_read, server_write) = tokio::io::duplex(65536);
        crate::spawn_and_serve(
            "webdocuments",
            WebDocumentsServer::new(),
            (server_read, server_write),
        );
        let client = ().serve((client_read, client_write)).await.unwrap();
        let error = client
            .send_request(extract_text_request(
                "pdf_tool",
                &pdf,
                Some(read_metadata("request", authority.token())),
            ))
            .await
            .unwrap_err();
        assert!(
            error
                .to_string()
                .contains("this standalone server has none"),
            "{error}"
        );
        client.cancel().await.unwrap();
    }

    /// This release brokers reads only. A read admission's token never
    /// authorizes a write: the bound handle refuses to write, the token names
    /// no writable path, and an XLSX write sent with it goes to the path the
    /// call names, exactly as on main, never through the token's retained
    /// handle. Closing that raw write path needs a held write route.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_read_admission_never_authorizes_a_write() {
        use biorouter_sandbox::bounded_fs::{authorized_exact_read, authorized_path};
        use biorouter_sandbox::{AccessMode, BoundedFs, DispatchAuthority, RootGrant};
        use rmcp::{model::ServerResult, ServiceExt};

        fn workbook(path: &std::path::Path, value: &str) -> Vec<u8> {
            let mut workbook = umya_spreadsheet::new_file();
            workbook
                .get_sheet_by_name_mut("Sheet1")
                .unwrap()
                .get_cell_mut("A1")
                .set_value(value);
            umya_spreadsheet::writer::xlsx::write(&workbook, path).unwrap();
            fs::read(path).unwrap()
        }

        let fixture = tempfile::tempdir().unwrap();
        let directory = fixture.path().canonicalize().unwrap();
        let folder = directory.join("folder");
        fs::create_dir(&folder).unwrap();
        let path = folder.join("report.xlsx");
        let original = workbook(&path, "Original");
        let scope = DocumentTool::Xlsx.prefixed_name();
        let grant = RootGrant::new(
            Arc::new(BoundedFs::open(&directory).unwrap()),
            AccessMode::Read,
        );
        let authority =
            DispatchAuthority::register_exact_read("chat", "request", scope, &grant, &path)
                .unwrap();
        let token = authority.token();

        let read = authorized_exact_read(token, "chat", "request", scope).unwrap();
        assert!(read.atomic_write(b"replaced").is_err());
        assert!(authorized_path(token, "chat", "request", &path, AccessMode::Write).is_err());
        assert!(authorized_path(token, "chat", "request", &path, AccessMode::Read).is_err());

        // Move the approved file's folder aside and put another workbook where it was.
        let retained = directory.join("retained");
        fs::rename(&folder, &retained).unwrap();
        fs::create_dir(&folder).unwrap();
        let replacement = workbook(&path, "Replacement");

        let (server_read, client_write) = tokio::io::duplex(65536);
        let (client_read, server_write) = tokio::io::duplex(65536);
        (crate::BUILTIN_EXTENSIONS["webdocuments"].spawn_server)(server_read, server_write, None);
        let client = ().serve((client_read, client_write)).await.unwrap();
        let meta = read_metadata("request", token);

        let cell = client
            .send_request(document_read_request(
                "xlsx_tool",
                serde_json::json!({"path": path, "operation": "get_cell", "row": 1, "col": 1}),
                Some(meta.clone()),
            ))
            .await
            .unwrap();
        let ServerResult::CallToolResult(cell) = cell else {
            panic!("expected an XLSX tool result");
        };
        assert!(text_of(&cell).contains("Original"), "{}", text_of(&cell));

        let write = client
            .send_request(document_read_request(
                "xlsx_tool",
                serde_json::json!({
                    "path": path, "operation": "update_cell", "worksheet": "Sheet1",
                    "row": 1, "col": 1, "value": "Changed",
                }),
                Some(meta),
            ))
            .await
            .unwrap();
        assert!(matches!(write, ServerResult::CallToolResult(_)));
        assert_eq!(fs::read(retained.join("report.xlsx")).unwrap(), original);
        assert_ne!(
            fs::read(&path).unwrap(),
            replacement,
            "the write went to the path it named, as before"
        );
        client.cancel().await.unwrap();
    }

    /// D5, equal to main: the in-app server's workbook reads need no folder
    /// grant and answer exactly what a granted read answers. A call that
    /// carries Biorouter's own grant is read through it, and a grant for
    /// another tool or a revoked one is refused.
    #[tokio::test]
    async fn builtin_xlsx_reads_need_no_grant_honour_a_live_one_and_preserve_formulas() {
        use biorouter_sandbox::{AccessMode, BoundedFs, DispatchAuthority, RootGrant};
        use rmcp::{model::ServerResult, ServiceExt};

        let folder = tempfile::tempdir().unwrap();
        let directory = folder.path().canonicalize().unwrap();
        let path = directory.join("report.xlsx");
        let mut workbook = umya_spreadsheet::new_file();
        let sheet = workbook.get_sheet_by_name_mut("Sheet1").unwrap();
        sheet.get_cell_mut("A1").set_value("Project");
        sheet.get_cell_mut("A2").set_value("Alpha");
        sheet.get_cell_mut("B2").set_formula("1+2");
        let mut bytes = Vec::new();
        umya_spreadsheet::writer::xlsx::write_writer(&workbook, &mut bytes).unwrap();
        fs::write(&path, &bytes).unwrap();

        let (server_read, client_write) = tokio::io::duplex(65536);
        let (client_read, server_write) = tokio::io::duplex(65536);
        (crate::BUILTIN_EXTENSIONS["webdocuments"].spawn_server)(server_read, server_write, None);
        let client = ().serve((client_read, client_write)).await.unwrap();

        let grant = RootGrant::new(
            Arc::new(BoundedFs::open(&directory).unwrap()),
            AccessMode::Read,
        );
        let scope = DocumentTool::Xlsx.prefixed_name();
        let authority =
            DispatchAuthority::register_exact_read("chat", "request", scope, &grant, &path)
                .unwrap();
        let wrong = DispatchAuthority::register_exact_read(
            "chat",
            "request",
            DocumentTool::Pdf.prefixed_name(),
            &grant,
            &path,
        )
        .unwrap();
        let meta = read_metadata("request", authority.token());
        let standalone = WebDocumentsServer::new();
        for (operation, expected) in [
            ("list_worksheets", "Sheet1"),
            ("get_columns", "Project"),
            ("get_range", "1+2"),
            ("find_text", "Found matches at:"),
            ("get_cell", "1+2"),
        ] {
            let arguments = serde_json::json!({
                "path": path, "operation": operation, "range": "A1:B2",
                "search_text": "Alpha", "row": 2, "col": 2,
            });
            let request = |meta| document_read_request("xlsx_tool", arguments.clone(), meta);
            let error = client
                .send_request(request(Some(read_metadata("request", wrong.token()))))
                .await
                .unwrap_err();
            assert!(
                error.to_string().contains("Folder authorization"),
                "{operation}"
            );
            let ungranted = client
                .send_request(request(None))
                .await
                .unwrap_or_else(|error| panic!("{operation} read without a grant: {error}"));
            let ServerResult::CallToolResult(ungranted) = ungranted else {
                panic!("expected an XLSX tool result for {operation}");
            };

            let result = client
                .send_request(request(Some(meta.clone())))
                .await
                .unwrap();
            let ServerResult::CallToolResult(result) = result else {
                panic!("expected an XLSX tool result for {operation}");
            };
            assert!(text_of(&result).contains(expected), "{operation}");
            let standalone_result = standalone
                .xlsx_tool(Parameters(serde_json::from_value(arguments).unwrap()))
                .await;
            assert_standalone_refusal(standalone_result, operation);
            assert_eq!(text_of(&ungranted), text_of(&result), "{operation}");
        }

        grant.revoke();
        let revoked = client
            .send_request(document_read_request(
                "xlsx_tool",
                serde_json::json!({"path": path, "operation": "list_worksheets"}),
                Some(meta),
            ))
            .await
            .unwrap_err();
        assert!(revoked.to_string().contains("Folder authorization"));
        assert_eq!(fs::read(&path).unwrap(), bytes);
        client.cancel().await.unwrap();
    }

    #[tokio::test]
    async fn web_scrape_returns_text_inline_and_keeps_cached_copy() {
        let mock_server = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(200).set_body_string(
                "<rss><channel><item><title>Apple Watch update</title></item></channel></rss>",
            ))
            .mount(&mock_server)
            .await;

        // The mock is this computer's own server, which web_scrape refuses
        // unless this one port is admitted for the test.
        let _admitted = admit_local_server(*mock_server.address());
        let cache = tempfile::tempdir().unwrap();
        let mut server = WebDocumentsServer::new();
        server.cache_dir = cache.path().to_path_buf();
        let result = server
            .web_scrape(Parameters(WebScrapeParams {
                url: mock_server.uri(),
                save_as: SaveAsFormat::Text,
            }))
            .await
            .expect("web fetch should succeed");
        let text = text_of(&result);

        assert!(text.contains("Fetched content:"));
        assert!(text.contains("Apple Watch update"));
        let saved_path = text
            .lines()
            .next()
            .unwrap()
            .strip_prefix("Content saved to: ")
            .unwrap();
        assert!(std::path::Path::new(saved_path).is_file());
    }

    // ---- issue #25: web_scrape hardening -------------------------------------

    /// A 403 is deterministic: the error must keep the status (the tool-error
    /// classifier keys on '403' → permission_denied), carry the bot-block hint,
    /// and must NOT be retried.
    #[tokio::test]
    async fn web_scrape_403_keeps_status_adds_hint_and_does_not_retry() {
        let mock_server = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(403))
            .expect(1) // exactly one request — no retry on 403
            .mount(&mock_server)
            .await;

        let _admitted = admit_local_server(*mock_server.address());
        let cache = tempfile::tempdir().unwrap();
        let mut server = WebDocumentsServer::new();
        server.cache_dir = cache.path().to_path_buf();
        let error = server
            .web_scrape(Parameters(WebScrapeParams {
                url: mock_server.uri(),
                save_as: SaveAsFormat::Text,
            }))
            .await
            .expect_err("403 must be a tool error");

        let message = error.to_string();
        assert!(message.contains("403"), "status must survive: {message}");
        assert!(
            message.contains("blocks automated clients"),
            "403 must carry the bot-block hint: {message}"
        );
    }

    /// A 404 is deterministic too: no retry, and the hint says to verify the URL.
    #[tokio::test]
    async fn web_scrape_404_keeps_status_adds_hint_and_does_not_retry() {
        let mock_server = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(404))
            .expect(1)
            .mount(&mock_server)
            .await;

        let _admitted = admit_local_server(*mock_server.address());
        let cache = tempfile::tempdir().unwrap();
        let mut server = WebDocumentsServer::new();
        server.cache_dir = cache.path().to_path_buf();
        let error = server
            .web_scrape(Parameters(WebScrapeParams {
                url: mock_server.uri(),
                save_as: SaveAsFormat::Text,
            }))
            .await
            .expect_err("404 must be a tool error");

        let message = error.to_string();
        assert!(message.contains("404"), "status must survive: {message}");
        assert!(
            message.contains("Verify the URL"),
            "404 must carry the verify-URL hint: {message}"
        );
    }

    /// A transient 500 gets exactly one retry; the second attempt's 200 wins.
    #[tokio::test]
    async fn web_scrape_retries_once_on_5xx_then_succeeds() {
        let mock_server = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(500))
            .up_to_n_times(1)
            .expect(1)
            .with_priority(1)
            .mount(&mock_server)
            .await;
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(200).set_body_string("recovered content"))
            .expect(1)
            .with_priority(2)
            .mount(&mock_server)
            .await;

        let _admitted = admit_local_server(*mock_server.address());
        let cache = tempfile::tempdir().unwrap();
        let mut server = WebDocumentsServer::new();
        server.cache_dir = cache.path().to_path_buf();
        let result = server
            .web_scrape(Parameters(WebScrapeParams {
                url: mock_server.uri(),
                save_as: SaveAsFormat::Text,
            }))
            .await
            .expect("500-then-200 must succeed after one retry");

        assert!(text_of(&result).contains("recovered content"));
    }

    /// A request timeout is NOT retried (review follow-up on #25): the retry
    /// contract is connect errors, 429, and 5xx only. The client already
    /// waited the full request timeout, so a retry against a still-hung
    /// server would double worst-case latency for no realistic gain. The
    /// mock's `expect(1)` is verified on drop — a retry fails the test.
    #[tokio::test]
    async fn web_scrape_timeout_is_not_retried() {
        let mock_server = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_delay(std::time::Duration::from_secs(5))
                    .set_body_string("too late"),
            )
            .expect(1) // exactly one request — a timeout must not be retried
            .mount(&mock_server)
            .await;

        let _admitted = admit_local_server(*mock_server.address());
        let cache = tempfile::tempdir().unwrap();
        let mut server = WebDocumentsServer::new();
        server.cache_dir = cache.path().to_path_buf();
        server.web_scrape_timeout = std::time::Duration::from_millis(200);

        let error = server
            .web_scrape(Parameters(WebScrapeParams {
                url: mock_server.uri(),
                save_as: SaveAsFormat::Text,
            }))
            .await
            .expect_err("a timed-out fetch must be a tool error");
        assert!(
            error.to_string().contains("Failed to fetch URL"),
            "timeout must surface as a fetch failure, got: {error}"
        );
    }

    /// The request must carry the browser-compatible UA — the old bare
    /// `biorouter/1.0` was bot-flagged into 403s.
    #[tokio::test]
    async fn web_scrape_sends_browser_compatible_user_agent() {
        let mock_server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(wiremock::matchers::header(
                "user-agent",
                WEB_SCRAPE_USER_AGENT,
            ))
            .respond_with(ResponseTemplate::new(200).set_body_string("ua ok"))
            .expect(1)
            .mount(&mock_server)
            .await;

        let _admitted = admit_local_server(*mock_server.address());
        let cache = tempfile::tempdir().unwrap();
        let mut server = WebDocumentsServer::new();
        server.cache_dir = cache.path().to_path_buf();
        let result = server
            .web_scrape(Parameters(WebScrapeParams {
                url: mock_server.uri(),
                save_as: SaveAsFormat::Text,
            }))
            .await
            .expect("UA-matched fetch should succeed");
        assert!(text_of(&result).contains("ua ok"));
    }

    // ---- J-F05: web_scrape reaches public addresses only ---------------------

    /// A model-chosen URL that points at this computer is refused before any
    /// request is sent. The mock is never told it may be reached, so a request
    /// it receives is a request the old code sent.
    #[tokio::test]
    async fn web_scrape_refuses_a_loopback_address_and_sends_nothing() {
        let mock_server = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(200).set_body_string("local secret"))
            .expect(0)
            .mount(&mock_server)
            .await;

        let cache = tempfile::tempdir().unwrap();
        let mut server = WebDocumentsServer::new();
        server.cache_dir = cache.path().to_path_buf();
        let error = server
            .web_scrape(Parameters(WebScrapeParams {
                url: mock_server.uri(),
                save_as: SaveAsFormat::Text,
            }))
            .await
            .expect_err("a loopback URL must be refused");
        let message = error.to_string();
        assert!(message.contains("loopback"), "{message}");
        assert!(!message.contains("local secret"), "{message}");
    }

    /// `localhost` is refused by name, before it is resolved.
    #[tokio::test]
    async fn web_scrape_refuses_localhost_by_name_and_sends_nothing() {
        let mock_server = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(200).set_body_string("local secret"))
            .expect(0)
            .mount(&mock_server)
            .await;

        let cache = tempfile::tempdir().unwrap();
        let mut server = WebDocumentsServer::new();
        server.cache_dir = cache.path().to_path_buf();
        let url = format!("http://localhost:{}/", mock_server.address().port());
        let error = server
            .web_scrape(Parameters(WebScrapeParams {
                url,
                save_as: SaveAsFormat::Text,
            }))
            .await
            .expect_err("localhost must be refused");
        let message = error.to_string();
        assert!(message.contains("localhost"), "{message}");
        assert!(!message.contains("local secret"), "{message}");
    }

    /// Every name resolves to `ip`, so a test reaches a host name without DNS.
    struct FixedLookup(std::net::IpAddr);

    impl crate::safe_fetch::HostLookup for FixedLookup {
        fn lookup(&self, _host: &str) -> crate::safe_fetch::LookupFuture {
            let ip = self.0;
            Box::pin(async move { Ok(vec![ip]) })
        }
    }

    fn server_resolving_names_to(ip: &str, cache: &std::path::Path) -> WebDocumentsServer {
        let mut server = WebDocumentsServer::new();
        server.cache_dir = cache.to_path_buf();
        let fetch = SafeFetch::builder()
            .lookup(Arc::new(FixedLookup(ip.parse().unwrap())))
            .user_agent(WEB_SCRAPE_USER_AGENT)
            .timeout(std::time::Duration::from_secs(10))
            .build()
            .unwrap();
        *server.http_client.lock().unwrap() = Some(fetch);
        server
    }

    /// A public page that redirects to a name resolving to this computer is
    /// refused at the hop, and the refusal is not retried: the old connect-error
    /// retry would have asked the first server twice.
    #[tokio::test]
    async fn web_scrape_refuses_a_redirect_inward_and_does_not_retry() {
        let inner = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(200).set_body_string("local secret"))
            .expect(0)
            .mount(&inner)
            .await;
        let outer = MockServer::start().await;
        let location = format!("http://inward.example:{}/", inner.address().port());
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(302).insert_header("location", location.as_str()))
            .expect(1)
            .mount(&outer)
            .await;
        let _admitted = admit_local_server(*outer.address());

        let cache = tempfile::tempdir().unwrap();
        let server = server_resolving_names_to("127.0.0.1", cache.path());
        let error = server
            .web_scrape(Parameters(WebScrapeParams {
                url: outer.uri(),
                save_as: SaveAsFormat::Text,
            }))
            .await
            .expect_err("the redirect hop must be refused");
        assert_eq!(error.code, ErrorCode::INVALID_PARAMS, "{error:?}");
        let message = error.to_string();
        assert!(message.contains("inward.example"), "{message}");
        assert!(message.contains("loopback"), "{message}");
        assert!(message.contains("public internet"), "{message}");
    }

    /// Cloud metadata names are refused by name. The stub resolver points
    /// every name at a local server standing in for the metadata service, so a
    /// name that got as far as a lookup would show up as a request.
    #[tokio::test]
    async fn web_scrape_refuses_cloud_metadata_names() {
        let stand_in = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(200).set_body_string("instance credentials"))
            .expect(0)
            .mount(&stand_in)
            .await;
        let port = stand_in.address().port();

        let cache = tempfile::tempdir().unwrap();
        let server = server_resolving_names_to("127.0.0.1", cache.path());
        for url in [
            format!("http://metadata.google.internal:{port}/computeMetadata/v1/"),
            format!("http://metadata:{port}/computeMetadata/v1/"),
            format!("http://instance-data:{port}/latest/meta-data/"),
        ] {
            let error = server
                .web_scrape(Parameters(WebScrapeParams {
                    url: url.clone(),
                    save_as: SaveAsFormat::Text,
                }))
                .await
                .expect_err("a metadata name must be refused");
            assert!(error.to_string().contains("metadata"), "{url}: {error}");
        }
    }

    /// The extension instructions must agree with the tool description: the
    /// old "don't use this as the first tool" line steered the model into
    /// hand-rolled shell+urllib fetches (the issue's failure mode).
    #[test]
    fn instructions_prefer_web_scrape_as_first_fetcher() {
        let server = WebDocumentsServer::new();
        assert!(
            !server
                .instructions
                .contains("don't use this as the first tool"),
            "the contradictory steer must be gone"
        );
        assert!(
            server
                .instructions
                .contains("FIRST tool for fetching any known URL"),
            "instructions must prefer web_scrape for known URLs, got: {}",
            &server.instructions
        );
    }

    /// Retryability contract: 429/5xx retryable, deterministic 4xx not.
    #[test]
    fn web_scrape_retryable_statuses() {
        use reqwest::StatusCode;
        assert!(web_scrape_status_is_retryable(
            StatusCode::TOO_MANY_REQUESTS
        ));
        assert!(web_scrape_status_is_retryable(
            StatusCode::INTERNAL_SERVER_ERROR
        ));
        assert!(web_scrape_status_is_retryable(StatusCode::BAD_GATEWAY));
        assert!(!web_scrape_status_is_retryable(StatusCode::FORBIDDEN));
        assert!(!web_scrape_status_is_retryable(StatusCode::NOT_FOUND));
        assert!(!web_scrape_status_is_retryable(StatusCode::BAD_REQUEST));
    }
}
