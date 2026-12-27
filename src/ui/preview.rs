use std::cell::RefCell;
use std::fs;
use std::io::Read;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use gpui::{
    AnyElement, App, Bounds, Context, ElementId, FontStyle, FontWeight, HighlightStyle,
    InteractiveText, IntoElement, ObjectFit, SharedString, StyledText, UnderlineStyle, Window,
    actions, canvas, div, fill, img, point, prelude::*, px, size,
};

use crate::assets::{ICON_CLOUD, ICON_EXTERNAL, ICON_EYE, ICON_FILE};
use crate::theme::Theme;
use crate::ui::app::{RustidianApp, Selection};
use crate::ui::primitives::{ButtonVariant, action_button, icon};
use crate::ui::tooltip::TooltipExt;
use crate::vault::drive::{
    GoogleWorkspaceLink, google_workspace_kind_for_ext, is_google_workspace_ext,
    parse_google_workspace_stub,
};
use crate::vault::{FileEntry, ResolvedLink, VaultIndex};

actions!(rustidian, [QuickLookFile]);

/// Maximum bytes read from disk for inline Markdown / code / SVG source previews.
const MAX_TEXT_PREVIEW_BYTES: usize = 32 * 1024;
/// Maximum lines rendered in inline Markdown / code previews.
const MAX_CODE_PREVIEW_LINES: usize = 160;
/// Maximum XML source lines shown below the live SVG graphic.
const MAX_SVG_SOURCE_LINES: usize = 24;
/// Maximum file size GPUI's `ImageAssetLoader` accepts locally (128 MiB).
const MAX_INLINE_IMAGE_BYTES: u64 = 128 * 1024 * 1024;
/// Maximum SVG file size to rasterize inline (8 MiB).
const MAX_INLINE_SVG_BYTES: u64 = 8 * 1024 * 1024;
/// Bounded main-thread cache entries so 60fps graph animation never hits disk.
const SNIPPET_CACHE_CAPACITY: usize = 8;

/// Platform-aware primary preview button label (`"Quick Look"` on macOS, `"Open Preview"` elsewhere).
pub const fn native_preview_label() -> &'static str {
    #[cfg(target_os = "macos")]
    {
        "Quick Look"
    }
    #[cfg(not(target_os = "macos"))]
    {
        "Open Preview"
    }
}

/// Platform-aware tooltip description for native preview actions.
pub const fn native_preview_tooltip() -> &'static str {
    #[cfg(target_os = "macos")]
    {
        "Preview file with native macOS Quick Look"
    }
    #[cfg(not(target_os = "macos"))]
    {
        "Open file preview with system application"
    }
}

/// Triggers macOS native Quick Look (`QLPreviewPanel`) when supported by the
/// window, or gracefully falls back to `cx.open_with_system(path)` on Windows/Linux.
///
/// Bind [`QuickLookFile`] to `"space"` in `"RustidianWorkspace && !PaperInput"`
/// so pressing Space again dismisses the macOS Quick Look panel seamlessly.
pub fn trigger_native_preview(path: &Path, window: &mut Window, cx: &mut App) {
    let abs_path = if path.is_absolute() {
        path.to_path_buf()
    } else {
        fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
    };
    if !abs_path.exists() {
        return;
    }
    if window.can_preview_files() {
        window.preview_file(&abs_path, &QuickLookFile);
    } else {
        cx.open_with_system(&abs_path);
    }
}

// ── File Preview Classification ──────────────────────────────────────────────

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MediaCategory {
    Video,
    Audio,
    Pdf,
    Document,
    Spreadsheet,
    Presentation,
    Archive,
    Font,
    Binary,
}

impl MediaCategory {
    pub fn label(self) -> &'static str {
        match self {
            MediaCategory::Video => "Video",
            MediaCategory::Audio => "Audio",
            MediaCategory::Pdf => "PDF Document",
            MediaCategory::Document => "Document",
            MediaCategory::Spreadsheet => "Spreadsheet",
            MediaCategory::Presentation => "Presentation",
            MediaCategory::Archive => "Archive",
            MediaCategory::Font => "Font",
            MediaCategory::Binary => "Binary File",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PreviewKind {
    Image,
    Svg,
    GoogleWorkspace,
    Markdown,
    Code,
    MediaOrDocument(MediaCategory),
}

pub fn classify_preview_kind(file: &FileEntry) -> PreviewKind {
    let ext = file.ext.as_str();
    let name_lower = file.name.to_ascii_lowercase();

    if matches!(
        ext,
        "png" | "jpg" | "jpeg" | "webp" | "gif" | "bmp" | "ico" | "tif" | "tiff" | "avif" | "qoi"
    ) {
        return PreviewKind::Image;
    }

    if ext == "svg" {
        return PreviewKind::Svg;
    }

    if is_google_workspace_ext(ext) {
        return PreviewKind::GoogleWorkspace;
    }

    if (file.is_markdown || matches!(ext, "md" | "markdown" | "mdx")) && !file.is_binary {
        return PreviewKind::Markdown;
    }

    if let Some(cat) = classify_media_category(ext) {
        return PreviewKind::MediaOrDocument(cat);
    }

    if !file.is_binary || is_code_or_text_ext(ext) || is_known_text_filename(&name_lower) {
        return PreviewKind::Code;
    }

    PreviewKind::MediaOrDocument(MediaCategory::Binary)
}

fn classify_media_category(ext: &str) -> Option<MediaCategory> {
    match ext {
        "mp4" | "mov" | "mkv" | "webm" | "avi" | "m4v" | "flv" | "wmv" => {
            Some(MediaCategory::Video)
        }
        "mp3" | "wav" | "flac" | "ogg" | "m4a" | "aac" | "opus" | "aiff" => {
            Some(MediaCategory::Audio)
        }
        "pdf" => Some(MediaCategory::Pdf),
        "doc" | "docx" | "rtf" | "odt" | "pages" | "epub" => Some(MediaCategory::Document),
        "xls" | "xlsx" | "ods" | "numbers" => Some(MediaCategory::Spreadsheet),
        "ppt" | "pptx" | "odp" | "key" => Some(MediaCategory::Presentation),
        "zip" | "tar" | "gz" | "tgz" | "bz2" | "xz" | "7z" | "rar" | "dmg" | "pkg" | "iso" => {
            Some(MediaCategory::Archive)
        }
        "ttf" | "otf" | "woff" | "woff2" => Some(MediaCategory::Font),
        _ => None,
    }
}

fn is_code_or_text_ext(ext: &str) -> bool {
    matches!(
        ext,
        "rs" | "ts"
            | "tsx"
            | "js"
            | "jsx"
            | "mjs"
            | "cjs"
            | "css"
            | "scss"
            | "sass"
            | "less"
            | "html"
            | "htm"
            | "json"
            | "jsonc"
            | "toml"
            | "yaml"
            | "yml"
            | "txt"
            | "text"
            | "sh"
            | "bash"
            | "zsh"
            | "fish"
            | "py"
            | "pyi"
            | "go"
            | "c"
            | "h"
            | "cpp"
            | "cc"
            | "cxx"
            | "hpp"
            | "java"
            | "kt"
            | "kts"
            | "swift"
            | "rb"
            | "php"
            | "sql"
            | "csv"
            | "tsv"
            | "xml"
            | "ini"
            | "cfg"
            | "conf"
            | "env"
            | "lock"
            | "log"
            | "lua"
            | "zig"
            | "ex"
            | "exs"
            | "erl"
            | "hs"
            | "ml"
            | "r"
            | "dart"
            | "vue"
            | "svelte"
            | "graphql"
            | "gql"
            | "proto"
            | "cmake"
            | "nix"
            | "tf"
    )
}

fn is_known_text_filename(name_lower: &str) -> bool {
    matches!(
        name_lower,
        "makefile"
            | "dockerfile"
            | "license"
            | "copying"
            | "authors"
            | "changelog"
            | "readme"
            | "gemfile"
            | "rakefile"
            | "procfile"
            | "justfile"
            | "cargo.lock"
    )
}

fn code_language_label(ext: &str, name: &str) -> &'static str {
    match ext {
        "rs" => "RUST",
        "ts" => "TYPESCRIPT",
        "tsx" => "TSX",
        "js" | "mjs" | "cjs" => "JAVASCRIPT",
        "jsx" => "JSX",
        "css" => "CSS",
        "scss" | "sass" => "SCSS",
        "html" | "htm" => "HTML",
        "json" | "jsonc" => "JSON",
        "toml" => "TOML",
        "yaml" | "yml" => "YAML",
        "py" | "pyi" => "PYTHON",
        "sh" | "bash" | "zsh" | "fish" => "SHELL",
        "go" => "GO",
        "c" | "h" => "C",
        "cpp" | "cc" | "cxx" | "hpp" => "C++",
        "swift" => "SWIFT",
        "java" => "JAVA",
        "kt" | "kts" => "KOTLIN",
        "rb" => "RUBY",
        "sql" => "SQL",
        "xml" => "XML",
        "svg" => "SVG XML",
        "csv" | "tsv" => "CSV",
        "ini" | "cfg" | "conf" | "env" => "CONFIG",
        "txt" | "text" | "log" => "PLAIN TEXT",
        _ => {
            let lower = name.to_ascii_lowercase();
            if lower == "makefile" {
                "MAKEFILE"
            } else if lower == "dockerfile" {
                "DOCKERFILE"
            } else if lower == "license" {
                "LICENSE"
            } else {
                "TEXT"
            }
        }
    }
}

fn is_comment_line(ext: &str, line: &str) -> bool {
    let trimmed = line.trim_start();
    if trimmed.is_empty() {
        return false;
    }
    match ext {
        "rs" | "ts" | "tsx" | "js" | "jsx" | "mjs" | "cjs" | "go" | "c" | "h" | "cpp" | "cc"
        | "cxx" | "hpp" | "java" | "kt" | "swift" | "dart" | "zig" | "css" | "scss" => {
            trimmed.starts_with("//") || trimmed.starts_with("/*") || trimmed.starts_with('*')
        }
        "py" | "pyi" | "sh" | "bash" | "zsh" | "toml" | "yaml" | "yml" | "rb" | "r" | "nix"
        | "env" | "ini" | "cfg" | "conf" => trimmed.starts_with('#'),
        "sql" | "lua" | "hs" => trimmed.starts_with("--"),
        "html" | "htm" | "xml" | "svg" => trimmed.starts_with("<!--"),
        _ => false,
    }
}

// ── Bounded Main-Thread Disk Snippet Cache ───────────────────────────────────

#[derive(Clone, Debug, PartialEq, Eq)]
struct SnippetCacheKey {
    path: PathBuf,
    size_bytes: u64,
    modified: Option<SystemTime>,
}

#[derive(Clone, Debug)]
struct TextSnippet {
    text: String,
    truncated: bool,
    is_binary_content: bool,
    unreadable: bool,
}

thread_local! {
    static SNIPPET_CACHE: RefCell<Vec<(SnippetCacheKey, TextSnippet)>> = const { RefCell::new(Vec::new()) };
    static WORKSPACE_STUB_CACHE: RefCell<Vec<(SnippetCacheKey, Option<GoogleWorkspaceLink>)>> = const { RefCell::new(Vec::new()) };
}

fn load_google_workspace_stub(file: &FileEntry) -> Option<GoogleWorkspaceLink> {
    let key = SnippetCacheKey {
        path: file.abs_path.clone(),
        size_bytes: file.size_bytes,
        modified: file.modified,
    };

    if let Some(cached) = WORKSPACE_STUB_CACHE.with(|cache| {
        cache
            .borrow()
            .iter()
            .find(|(k, _)| *k == key)
            .map(|(_, v)| v.clone())
    }) {
        return cached;
    }

    let parsed = parse_google_workspace_stub(&file.abs_path);

    WORKSPACE_STUB_CACHE.with(|cache| {
        let mut cache = cache.borrow_mut();
        if cache.len() >= SNIPPET_CACHE_CAPACITY {
            cache.remove(0);
        }
        cache.push((key, parsed.clone()));
    });

    parsed
}

fn extract_url_domain(url: &str) -> String {
    let without_scheme = url
        .trim()
        .strip_prefix("https://")
        .or_else(|| url.trim().strip_prefix("http://"))
        .unwrap_or(url.trim());
    let host_port = without_scheme
        .split(['/', '?', '#'])
        .next()
        .unwrap_or(without_scheme);
    let host = host_port
        .rsplit_once('@')
        .map(|(_, h)| h)
        .unwrap_or(host_port);
    host.split(':').next().unwrap_or(host).to_string()
}

fn load_text_snippet(file: &FileEntry) -> TextSnippet {
    let key = SnippetCacheKey {
        path: file.abs_path.clone(),
        size_bytes: file.size_bytes,
        modified: file.modified,
    };

    if let Some(cached) = SNIPPET_CACHE.with(|cache| {
        cache
            .borrow()
            .iter()
            .find(|(k, _)| *k == key)
            .map(|(_, v)| v.clone())
    }) {
        return cached;
    }

    let snippet = read_text_snippet_from_disk(&file.abs_path, &file.preview_lines);

    SNIPPET_CACHE.with(|cache| {
        let mut cache = cache.borrow_mut();
        if cache.len() >= SNIPPET_CACHE_CAPACITY {
            cache.remove(0);
        }
        cache.push((key, snippet.clone()));
    });

    snippet
}

fn read_text_snippet_from_disk(path: &Path, fallback_lines: &[String]) -> TextSnippet {
    let Ok(f) = fs::File::open(path) else {
        if !fallback_lines.is_empty() {
            return TextSnippet {
                text: fallback_lines.join("\n"),
                truncated: false,
                is_binary_content: false,
                unreadable: false,
            };
        }
        return TextSnippet {
            text: String::new(),
            truncated: false,
            is_binary_content: false,
            unreadable: true,
        };
    };

    let mut buf = Vec::with_capacity(MAX_TEXT_PREVIEW_BYTES.min(8192));
    if f.take((MAX_TEXT_PREVIEW_BYTES + 1) as u64)
        .read_to_end(&mut buf)
        .is_err()
    {
        return TextSnippet {
            text: fallback_lines.join("\n"),
            truncated: false,
            is_binary_content: false,
            unreadable: fallback_lines.is_empty(),
        };
    }

    decode_text_snippet(&buf, MAX_TEXT_PREVIEW_BYTES)
}

/// Decodes a bounded raw byte slice into a clean UTF-8 preview snippet, handling
/// NUL-byte binary detection and truncated multi-byte UTF-8 boundaries safely.
fn decode_text_snippet(raw: &[u8], max_bytes: usize) -> TextSnippet {
    let truncated = raw.len() > max_bytes;
    let slice = if truncated { &raw[..max_bytes] } else { raw };

    // Detect NUL bytes in leading 4 KiB to catch binary files with text extensions.
    let probe_len = slice.len().min(4096);
    if slice[..probe_len].contains(&0) {
        return TextSnippet {
            text: String::new(),
            truncated,
            is_binary_content: true,
            unreadable: false,
        };
    }

    let text = match std::str::from_utf8(slice) {
        Ok(valid) => valid.to_string(),
        Err(err) => {
            if truncated && err.error_len().is_none() {
                // Clean cut at the UTF-8 character boundary when hitting the byte cap.
                String::from_utf8_lossy(&slice[..err.valid_up_to()]).into_owned()
            } else {
                String::from_utf8_lossy(slice).into_owned()
            }
        }
    };

    TextSnippet {
        text,
        truncated,
        is_binary_content: false,
        unreadable: false,
    }
}

// ── Rich Markdown Paper Preview Parser ───────────────────────────────────────

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FrontmatterField {
    pub key: String,
    pub value: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ListMarker {
    Bullet,
    Number(usize),
    TaskUnchecked,
    TaskChecked,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MdBlock {
    Heading {
        level: u8,
        text: String,
    },
    Paragraph(String),
    BulletItem {
        depth: usize,
        marker: ListMarker,
        text: String,
    },
    Blockquote(Vec<String>),
    CodeBlock {
        lang: Option<String>,
        lines: Vec<String>,
    },
    HorizontalRule,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ParsedMarkdownPreview {
    pub frontmatter: Vec<FrontmatterField>,
    pub blocks: Vec<MdBlock>,
    pub truncated: bool,
}

pub fn parse_markdown_preview(raw: &str, source_truncated: bool) -> ParsedMarkdownPreview {
    let content = raw.strip_prefix('\u{feff}').unwrap_or(raw);
    let lines: Vec<&str> = content.lines().collect();
    let mut out = ParsedMarkdownPreview {
        frontmatter: Vec::new(),
        blocks: Vec::new(),
        truncated: source_truncated,
    };

    let mut idx = 0usize;

    // 1. Optional YAML frontmatter (`---` ... `---` / `...`)
    if lines.first().map(|l| l.trim()) == Some("---") {
        if let Some(end_idx) = lines
            .iter()
            .enumerate()
            .skip(1)
            .find(|(_, l)| {
                let t = l.trim();
                t == "---" || t == "..."
            })
            .map(|(i, _)| i)
        {
            out.frontmatter = parse_frontmatter_fields(&lines[1..end_idx]);
            idx = end_idx + 1;
        }
    }

    // 2. Structured body blocks (capped to keep inspector snappy on huge docs)
    const MAX_BODY_LINES: usize = 160;
    let body_end = (idx + MAX_BODY_LINES).min(lines.len());
    if lines.len() > body_end {
        out.truncated = true;
    }

    while idx < body_end {
        let line = lines[idx];
        let trimmed = line.trim();

        if trimmed.is_empty() {
            idx += 1;
            continue;
        }

        // Fenced code block (``` or ~~~)
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            let fence_char = trimmed.chars().next().unwrap_or('`');
            let fence_len = trimmed.chars().take_while(|&c| c == fence_char).count();
            let lang_raw = trimmed[fence_len..].trim();
            let lang = if lang_raw.is_empty() {
                None
            } else {
                Some(lang_raw.split_whitespace().next().unwrap_or(lang_raw).to_string())
            };
            idx += 1;
            let mut code_lines = Vec::new();
            while idx < body_end {
                let inner = lines[idx];
                let inner_trim = inner.trim();
                if inner_trim.chars().take_while(|&c| c == fence_char).count() >= fence_len
                    && inner_trim.chars().all(|c| c == fence_char)
                {
                    idx += 1;
                    break;
                }
                code_lines.push(inner.to_string());
                idx += 1;
            }
            out.blocks.push(MdBlock::CodeBlock {
                lang,
                lines: code_lines,
            });
            continue;
        }

        // Horizontal rule (`---`, `***`, `___`)
        if is_horizontal_rule(trimmed) {
            out.blocks.push(MdBlock::HorizontalRule);
            idx += 1;
            continue;
        }

        // Heading (`#`..`######`)
        if let Some((level, text)) = parse_md_heading(trimmed) {
            out.blocks.push(MdBlock::Heading {
                level,
                text: text.to_string(),
            });
            idx += 1;
            continue;
        }

        // Blockquote (`> ...`)
        if trimmed.starts_with('>') {
            let mut quote_lines = Vec::new();
            while idx < body_end {
                let qt = lines[idx].trim();
                if let Some(rest) = qt.strip_prefix('>') {
                    let clean = rest.strip_prefix(' ').unwrap_or(rest).trim_end();
                    if !clean.is_empty() || !quote_lines.is_empty() {
                        quote_lines.push(clean.to_string());
                    }
                    idx += 1;
                } else {
                    break;
                }
            }
            while quote_lines.last().is_some_and(|l| l.is_empty()) {
                quote_lines.pop();
            }
            if !quote_lines.is_empty() {
                out.blocks.push(MdBlock::Blockquote(quote_lines));
            }
            continue;
        }

        // Bullet / task / numbered list item
        if let Some((depth, marker, text)) = parse_list_item(line) {
            out.blocks.push(MdBlock::BulletItem {
                depth,
                marker,
                text: text.to_string(),
            });
            idx += 1;
            continue;
        }

        // Paragraph (group consecutive plain lines)
        let mut para = String::new();
        while idx < body_end {
            let pline = lines[idx];
            let ptrim = pline.trim();
            if ptrim.is_empty()
                || ptrim.starts_with("```")
                || ptrim.starts_with("~~~")
                || ptrim.starts_with('>')
                || is_horizontal_rule(ptrim)
                || parse_md_heading(ptrim).is_some()
                || parse_list_item(pline).is_some()
            {
                break;
            }
            if !para.is_empty() {
                para.push(' ');
            }
            para.push_str(ptrim);
            idx += 1;
        }
        if !para.is_empty() {
            out.blocks.push(MdBlock::Paragraph(para));
        }
    }

    out
}

fn parse_frontmatter_fields(lines: &[&str]) -> Vec<FrontmatterField> {
    let mut fields: Vec<FrontmatterField> = Vec::new();
    let mut active_list_idx: Option<usize> = None;

    for &raw in lines {
        let trimmed = raw.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }

        if let Some(list_idx) = active_list_idx {
            if let Some(item) = trimmed.strip_prefix('-') {
                let val = item.trim().trim_matches(['"', '\'']);
                if !val.is_empty() {
                    if !fields[list_idx].value.is_empty() {
                        fields[list_idx].value.push_str(", ");
                    }
                    fields[list_idx].value.push_str(val);
                }
                continue;
            } else {
                active_list_idx = None;
            }
        }

        if fields.len() >= 10 {
            break;
        }

        if let Some((key, rest)) = trimmed.split_once(':') {
            let key = key.trim().to_string();
            if key.is_empty() {
                continue;
            }
            let val_raw = rest.trim();
            let value = if val_raw.starts_with('[') && val_raw.ends_with(']') && val_raw.len() >= 2
            {
                val_raw[1..val_raw.len() - 1]
                    .split(',')
                    .map(|p| p.trim().trim_matches(['"', '\'']))
                    .filter(|p| !p.is_empty())
                    .collect::<Vec<_>>()
                    .join(", ")
            } else {
                val_raw.trim_matches(['"', '\'']).to_string()
            };

            let is_empty_list_start = val_raw.is_empty();
            fields.push(FrontmatterField { key, value });
            if is_empty_list_start {
                active_list_idx = Some(fields.len() - 1);
            }
        }
    }

    fields.retain(|f| !f.value.is_empty());
    fields
}

fn is_horizontal_rule(trimmed: &str) -> bool {
    let compact: String = trimmed.chars().filter(|c| !c.is_whitespace()).collect();
    if compact.len() < 3 {
        return false;
    }
    let first = compact.chars().next().unwrap_or(' ');
    matches!(first, '-' | '*' | '_') && compact.chars().all(|c| c == first)
}

fn parse_md_heading(trimmed: &str) -> Option<(u8, &str)> {
    let hashes = trimmed.bytes().take_while(|&b| b == b'#').count();
    if (1..=6).contains(&hashes) {
        let rest = &trimmed[hashes..];
        if rest.starts_with(' ') || rest.starts_with('\t') {
            let text = rest.trim().trim_end_matches('#').trim();
            if !text.is_empty() {
                return Some((hashes as u8, text));
            }
        }
    }
    None
}

fn parse_list_item(line: &str) -> Option<(usize, ListMarker, &str)> {
    let leading_spaces = line
        .chars()
        .take_while(|c| *c == ' ' || *c == '\t')
        .map(|c| if c == '\t' { 2 } else { 1 })
        .sum::<usize>();
    let depth = (leading_spaces / 2).min(3);
    let trimmed = line.trim_start();

    // Unordered / task list (`- `, `* `, `+ `)
    for prefix in ["- ", "* ", "+ "] {
        if let Some(rest) = trimmed.strip_prefix(prefix) {
            if let Some(task) = rest.strip_prefix("[ ] ") {
                return Some((depth, ListMarker::TaskUnchecked, task.trim()));
            }
            if let Some(task) = rest
                .strip_prefix("[x] ")
                .or_else(|| rest.strip_prefix("[X] "))
            {
                return Some((depth, ListMarker::TaskChecked, task.trim()));
            }
            return Some((depth, ListMarker::Bullet, rest.trim()));
        }
    }

    // Ordered list (`1. `, `2) `)
    let digit_len = trimmed.bytes().take_while(|b| b.is_ascii_digit()).count();
    if digit_len > 0 && digit_len <= 4 {
        let after_digits = &trimmed[digit_len..];
        if let Some(rest) = after_digits
            .strip_prefix(". ")
            .or_else(|| after_digits.strip_prefix(") "))
        {
            if let Ok(num) = trimmed[..digit_len].parse::<usize>() {
                return Some((depth, ListMarker::Number(num), rest.trim()));
            }
        }
    }

    None
}

// ── Inline Markdown & Interactive [[Wikilink]] Tokenizer ─────────────────────

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InlineWikiLink {
    pub range: Range<usize>,
    pub resolved_file_id: Option<usize>,
    pub unresolved_key: Option<String>,
}

#[derive(Clone, Debug)]
pub struct ParsedInlineText {
    pub plain: String,
    pub highlights: Vec<(Range<usize>, HighlightStyle)>,
    pub mono_ranges: Vec<(Range<usize>, SharedString)>,
    pub links: Vec<InlineWikiLink>,
}

pub fn parse_inline_markdown(
    input: &str,
    outgoing_links: &[ResolvedLink],
    vault: Option<&VaultIndex>,
) -> ParsedInlineText {
    let mut plain = String::with_capacity(input.len());
    let mut highlights: Vec<(Range<usize>, HighlightStyle)> = Vec::new();
    let mut mono_ranges: Vec<(Range<usize>, SharedString)> = Vec::new();
    let mut links: Vec<InlineWikiLink> = Vec::new();

    let mut i = 0usize;
    let len = input.len();

    while i < len {
        let rest = &input[i..];

        // 1. Inline code span (`...`)
        if rest.starts_with('`') {
            if let Some(close_rel) = rest[1..].find('`') {
                let inner = &rest[1..1 + close_rel];
                if !inner.is_empty() {
                    let start = plain.len();
                    plain.push_str(inner);
                    let end = plain.len();
                    highlights.push((
                        start..end,
                        HighlightStyle {
                            color: Some(Theme::ink().into()),
                            background_color: Some(Theme::track().into()),
                            ..Default::default()
                        },
                    ));
                    mono_ranges.push((start..end, SharedString::from(Theme::font_mono())));
                    i += 1 + close_rel + 1;
                    continue;
                }
            }
        }

        // 2. [[wikilink]] or ![[embed]]
        if rest.starts_with("![[") || rest.starts_with("[[") {
            let prefix_len = if rest.starts_with("![[") { 3 } else { 2 };
            if let Some(close_rel) = rest[prefix_len..].find("]]") {
                let inner = rest[prefix_len..prefix_len + close_rel].trim();
                if !inner.is_empty() {
                    let (target_part, alias) = match inner.split_once('|') {
                        Some((t, a)) => {
                            let a_trim = a.trim();
                            (
                                t.trim(),
                                if a_trim.is_empty() {
                                    None
                                } else {
                                    Some(a_trim)
                                },
                            )
                        }
                        None => (inner, None),
                    };
                    let target = target_part
                        .split_once('#')
                        .map(|(t, _)| t.trim())
                        .unwrap_or(target_part)
                        .trim();
                    let display = alias.unwrap_or(target);
                    if !display.is_empty() && !target.is_empty() {
                        let (resolved_file_id, unresolved_key) =
                            resolve_inline_wikilink(target, outgoing_links, vault);
                        let start = plain.len();
                        plain.push_str(display);
                        let end = plain.len();

                        let style = if resolved_file_id.is_some() {
                            HighlightStyle {
                                color: Some(Theme::ballpoint_blue().into()),
                                background_color: Some(Theme::ballpoint_blue_bg().into()),
                                font_weight: Some(FontWeight::MEDIUM),
                                underline: Some(UnderlineStyle {
                                    color: Some(Theme::ballpoint_blue().into()),
                                    thickness: px(1.0),
                                    wavy: false,
                                }),
                                ..Default::default()
                            }
                        } else {
                            HighlightStyle {
                                color: Some(Theme::stamp_red().into()),
                                background_color: Some(Theme::stamp_red_bg().into()),
                                font_weight: Some(FontWeight::MEDIUM),
                                underline: Some(UnderlineStyle {
                                    color: Some(Theme::stamp_red().into()),
                                    thickness: px(1.0),
                                    wavy: true,
                                }),
                                ..Default::default()
                            }
                        };

                        highlights.push((start..end, style));
                        links.push(InlineWikiLink {
                            range: start..end,
                            resolved_file_id,
                            unresolved_key,
                        });
                        i += prefix_len + close_rel + 2;
                        continue;
                    }
                }
            }
        }

        // 3. Bold (**...**)
        if rest.starts_with("**") && !rest.starts_with("***") {
            if let Some(close_rel) = rest[2..].find("**") {
                let inner = &rest[2..2 + close_rel];
                if !inner.is_empty() && !inner.starts_with(' ') && !inner.ends_with(' ') {
                    let start = plain.len();
                    plain.push_str(inner);
                    let end = plain.len();
                    highlights.push((
                        start..end,
                        HighlightStyle {
                            font_weight: Some(FontWeight::SEMIBOLD),
                            color: Some(Theme::ink().into()),
                            ..Default::default()
                        },
                    ));
                    i += 2 + close_rel + 2;
                    continue;
                }
            }
        }

        // 4. Italic (*...*)
        if rest.starts_with('*') && !rest.starts_with("**") && !rest.starts_with("* ") {
            if let Some(close_rel) = rest[1..].find('*') {
                let inner = &rest[1..1 + close_rel];
                if !inner.is_empty() && !inner.starts_with(' ') && !inner.ends_with(' ') {
                    let start = plain.len();
                    plain.push_str(inner);
                    let end = plain.len();
                    highlights.push((
                        start..end,
                        HighlightStyle {
                            font_style: Some(FontStyle::Italic),
                            ..Default::default()
                        },
                    ));
                    i += 1 + close_rel + 1;
                    continue;
                }
            }
        }

        // 5. Standard Markdown link `[label](url)`
        if rest.starts_with('[') && !rest.starts_with("[[") {
            if let Some(mid) = rest[1..].find("](") {
                let label = &rest[1..1 + mid];
                let after = &rest[1 + mid + 2..];
                if !label.is_empty() && !label.contains('[') && !label.contains(']') {
                    if let Some(close_paren) = after.find(')') {
                        let url = &after[..close_paren];
                        if !url.is_empty() && !url.contains(char::is_whitespace) {
                            let start = plain.len();
                            plain.push_str(label);
                            let end = plain.len();
                            highlights.push((
                                start..end,
                                HighlightStyle {
                                    color: Some(Theme::ballpoint_blue().into()),
                                    underline: Some(UnderlineStyle {
                                        color: Some(Theme::ballpoint_blue().into()),
                                        thickness: px(1.0),
                                        wavy: false,
                                    }),
                                    ..Default::default()
                                },
                            ));
                            i += 1 + mid + 2 + close_paren + 1;
                            continue;
                        }
                    }
                }
            }
        }

        // Default: consume one UTF-8 character
        if let Some(ch) = rest.chars().next() {
            plain.push(ch);
            i += ch.len_utf8();
        } else {
            break;
        }
    }

    ParsedInlineText {
        plain,
        highlights,
        mono_ranges,
        links,
    }
}

fn canonical_link_key(target: &str) -> String {
    let normalized = target.replace('\\', "/");
    let trimmed = normalized.trim_matches('/');
    trimmed
        .strip_suffix(".md")
        .or_else(|| trimmed.strip_suffix(".MD"))
        .unwrap_or(trimmed)
        .to_lowercase()
}

fn resolve_inline_wikilink(
    target: &str,
    outgoing_links: &[ResolvedLink],
    vault: Option<&VaultIndex>,
) -> (Option<usize>, Option<String>) {
    let key = canonical_link_key(target);

    for link in outgoing_links {
        if link.target.eq_ignore_ascii_case(target)
            || canonical_link_key(&link.target) == key
            || link.unresolved_key.as_deref() == Some(key.as_str())
        {
            return (link.target_file, link.unresolved_key.clone());
        }
    }

    if let Some(v) = vault {
        let stem_key = key.rsplit('/').next().unwrap_or(&key);
        if let Some(f) = v.files.iter().find(|f| {
            f.rel_path.to_lowercase() == key
                || f.rel_path
                    .to_lowercase()
                    .strip_suffix(".md")
                    .is_some_and(|s| s == key)
                || f.stem.to_lowercase() == stem_key
        }) {
            return (Some(f.id), None);
        }
    }

    (None, Some(key))
}

// ── Inspector Preview Rendering ──────────────────────────────────────────────

impl RustidianApp {
    /// Renders the inline square-paper (`0px` corners) native preview for any file type
    /// inside the right Inspector sheet.
    pub(crate) fn render_file_preview(
        &self,
        file: &FileEntry,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        match classify_preview_kind(file) {
            PreviewKind::Image => self.render_image_preview(file, cx).into_any_element(),
            PreviewKind::Svg => self.render_svg_preview(file, cx).into_any_element(),
            PreviewKind::GoogleWorkspace => {
                self.render_google_workspace_card(file, cx).into_any_element()
            }
            PreviewKind::Markdown => self.render_markdown_preview(file, cx).into_any_element(),
            PreviewKind::Code => self.render_code_preview(file, cx).into_any_element(),
            PreviewKind::MediaOrDocument(cat) => {
                self.render_media_document_card(file, cat, cx).into_any_element()
            }
        }
    }

    fn render_google_workspace_card(
        &self,
        file: &FileEntry,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let stub = load_google_workspace_stub(file);
        let kind_label = stub
            .as_ref()
            .map(|s| s.kind)
            .or_else(|| google_workspace_kind_for_ext(&file.ext))
            .unwrap_or("Google Workspace");
        let ext_badge = if file.ext.is_empty() {
            "GDOC".to_string()
        } else {
            file.ext.to_ascii_uppercase()
        };
        let domain = stub
            .as_ref()
            .map(|s| extract_url_domain(&s.url))
            .filter(|d| !d.is_empty());
        let abs_quick = file.abs_path.clone();
        let abs_open = file.abs_path.clone();
        let file_id = file.id;

        // Square paper card (`0px` corners — Giấy UI Rule #1)
        div()
            .w_full()
            .bg(Theme::paper())
            .border_1()
            .border_color(Theme::hairline())
            .flex()
            .flex_col()
            // Top specimen header
            .child(
                div()
                    .w_full()
                    .p(px(14.))
                    .bg(Theme::surface())
                    .border_b_1()
                    .border_color(Theme::hairline())
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        div()
                            .size(px(44.))
                            .bg(Theme::paper())
                            .border_1()
                            .border_color(Theme::hairline())
                            .flex()
                            .flex_col()
                            .items_center()
                            .justify_center()
                            .gap(px(2.))
                            .child(icon(ICON_CLOUD, 17.0, Theme::ballpoint_blue()))
                            .child(
                                div()
                                    .font_family(Theme::font_mono())
                                    .text_size(px(8.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(Theme::ink_subtle())
                                    .child(ext_badge),
                            ),
                    )
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_size(px(Theme::TEXT_UI))
                            .text_color(Theme::ink())
                            .child(kind_label),
                    )
                    .when_some(domain.clone(), |el, host| {
                        el.child(
                            div()
                                .px(px(6.))
                                .py(px(2.))
                                .bg(Theme::ballpoint_blue_bg())
                                .font_family(Theme::font_mono())
                                .text_size(px(11.))
                                .text_color(Theme::ballpoint_blue())
                                .child(host),
                        )
                    })
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .font_family(Theme::font_mono())
                            .text_size(px(11.))
                            .text_color(Theme::ink_muted())
                            .child(file.formatted_size())
                            .child("·")
                            .child(file.formatted_modified()),
                    ),
            )
            // Bottom controls & URL readout
            .child(match stub {
                Some(link) => {
                    let url_open = link.url.clone();
                    let url_tip = link.url.clone();
                    let host_label = domain.unwrap_or_else(|| "browser".to_string());
                    let btn_tip = format!("Open {} in browser ({host_label})", link.kind);

                    div()
                        .w_full()
                        .p(px(12.))
                        .flex()
                        .flex_col()
                        .gap(px(8.))
                        .child(
                            div()
                                .flex()
                                .flex_wrap()
                                .items_center()
                                .gap(px(6.))
                                .child(
                                    action_button(
                                        SharedString::from(format!("gws-open-browser-{file_id}")),
                                        "Open in Browser",
                                        Some(ICON_EXTERNAL),
                                        ButtonVariant::Ink,
                                    )
                                    .paper_tooltip(btn_tip)
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        window.focus(&this.focus_handle, cx);
                                        cx.open_url(&url_open);
                                    })),
                                )
                                .child(
                                    action_button(
                                        SharedString::from(format!("gws-quick-look-{file_id}")),
                                        native_preview_label(),
                                        Some(ICON_EYE),
                                        ButtonVariant::Secondary,
                                    )
                                    .paper_tooltip_with_shortcut(native_preview_tooltip(), "Space")
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        window.focus(&this.focus_handle, cx);
                                        if abs_quick.exists() {
                                            trigger_native_preview(&abs_quick, window, cx);
                                        } else {
                                            this.show_toast("File no longer exists on disk", true);
                                            cx.notify();
                                        }
                                    })),
                                ),
                        )
                        .child(
                            div()
                                .id(SharedString::from(format!("gws-url-{file_id}")))
                                .w_full()
                                .min_w_0()
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_ellipsis()
                                .font_family(Theme::font_mono())
                                .text_size(px(10.5))
                                .text_color(Theme::ink_subtle())
                                .paper_tooltip(url_tip)
                                .child(link.url),
                        )
                        .into_any_element()
                }
                None => div()
                    .w_full()
                    .p(px(12.))
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(
                        div()
                            .w_full()
                            .p(px(8.))
                            .border_1()
                            .border_dashed()
                            .border_color(Theme::rule())
                            .text_size(px(11.))
                            .line_height(px(16.))
                            .text_color(Theme::ink_muted())
                            .child(
                                "Could not parse Google Workspace link from this stub file — open with Google Drive app.",
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap(px(6.))
                            .child(
                                action_button(
                                    SharedString::from(format!("gws-fallback-open-{file_id}")),
                                    "Open in App",
                                    Some(ICON_EXTERNAL),
                                    ButtonVariant::Secondary,
                                )
                                .paper_tooltip("Open stub file with default system application")
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    window.focus(&this.focus_handle, cx);
                                    if abs_open.exists() {
                                        cx.open_with_system(&abs_open);
                                    } else {
                                        this.show_toast("File no longer exists on disk", true);
                                        cx.notify();
                                    }
                                })),
                            ),
                    )
                    .into_any_element(),
            })
    }

    fn render_image_preview(&self, file: &FileEntry, cx: &mut Context<Self>) -> impl IntoElement {
        let fmt_label = if file.ext.is_empty() {
            "IMAGE".to_string()
        } else {
            file.ext.to_ascii_uppercase()
        };
        let size_label = file.formatted_size();
        let abs_quick = file.abs_path.clone();
        let abs_img = file.abs_path.clone();
        let too_large = file.size_bytes > MAX_INLINE_IMAGE_BYTES;
        let is_empty = file.size_bytes == 0;
        let img_id = SharedString::from(format!("insp-img-{}-{}", file.id, file.size_bytes));
        let fmt_fallback = fmt_label.clone();

        div()
            .w_full()
            .bg(Theme::paper())
            .border_1()
            .border_color(Theme::hairline())
            .flex()
            .flex_col()
            // Square visual stage (`0px` corners) with quiet paper checkerboard
            .child(
                div()
                    .relative()
                    .w_full()
                    .min_h(px(124.))
                    .max_h(px(240.))
                    .bg(Theme::surface())
                    .overflow_hidden()
                    .flex()
                    .items_center()
                    .justify_center()
                    .p(px(8.))
                    .child(render_checkerboard_backdrop())
                    .child(if is_empty {
                        render_image_fallback_box("Empty image file (0 B).")
                    } else if too_large {
                        render_image_fallback_box(
                            "Image exceeds 128 MB inline limit — open with Quick Look.",
                        )
                    } else {
                        img(abs_img)
                            .id(img_id)
                            .w_full()
                            .max_h(px(224.))
                            .object_fit(ObjectFit::Contain)
                            .with_loading(|| {
                                div()
                                    .w_full()
                                    .h(px(110.))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .font_family(Theme::font_mono())
                                    .text_size(px(11.))
                                    .text_color(Theme::ink_muted())
                                    .child("Loading image...")
                                    .into_any_element()
                            })
                            .with_fallback(move || {
                                render_image_fallback_box(format!(
                                    "Could not decode {fmt_fallback} preview — try Quick Look or Open."
                                ))
                            })
                            .into_any_element()
                    }),
            )
            // Crisp bottom metadata + Quick Look strip
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.))
                    .px(px(10.))
                    .py(px(8.))
                    .bg(Theme::paper())
                    .border_t_1()
                    .border_color(Theme::hairline())
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .min_w_0()
                            .child(
                                div()
                                    .px(px(5.))
                                    .py(px(1.))
                                    .bg(Theme::track())
                                    .font_family(Theme::font_mono())
                                    .text_size(px(10.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(Theme::ink_muted())
                                    .child(fmt_label),
                            )
                            .child(
                                div()
                                    .font_family(Theme::font_mono())
                                    .text_size(px(11.))
                                    .text_color(Theme::ink_muted())
                                    .child(size_label),
                            ),
                    )
                    .child(
                        action_button(
                            SharedString::from(format!("preview-img-ql-{}", file.id)),
                            native_preview_label(),
                            Some(ICON_EYE),
                            ButtonVariant::Secondary,
                        )
                        .paper_tooltip_with_shortcut(native_preview_tooltip(), "Space")
                        .on_click(cx.listener(move |this, _, window, cx| {
                            window.focus(&this.focus_handle, cx);
                            if abs_quick.exists() {
                                trigger_native_preview(&abs_quick, window, cx);
                            } else {
                                this.show_toast("File no longer exists on disk", true);
                                cx.notify();
                            }
                        })),
                    ),
            )
    }

    fn render_svg_preview(&self, file: &FileEntry, cx: &mut Context<Self>) -> impl IntoElement {
        let abs_img = file.abs_path.clone();
        let abs_quick = file.abs_path.clone();
        let size_label = file.formatted_size();
        let snippet = load_text_snippet(file);
        let xml_lines: Vec<String> = if !snippet.is_binary_content && !snippet.unreadable {
            snippet
                .text
                .lines()
                .take(MAX_SVG_SOURCE_LINES)
                .map(|l| l.to_string())
                .collect()
        } else {
            Vec::new()
        };
        let has_more_xml = snippet.truncated
            || snippet.text.lines().count() > MAX_SVG_SOURCE_LINES;
        let can_render_inline =
            file.size_bytes > 0 && file.size_bytes <= MAX_INLINE_SVG_BYTES && !snippet.is_binary_content;
        let svg_id = SharedString::from(format!("insp-svg-{}-{}", file.id, file.size_bytes));

        div()
            .w_full()
            .bg(Theme::paper())
            .border_1()
            .border_color(Theme::hairline())
            .flex()
            .flex_col()
            // Live rasterized SVG visual preview via GPUI's usvg/resvg image loader
            .child(
                div()
                    .relative()
                    .w_full()
                    .min_h(px(110.))
                    .max_h(px(200.))
                    .bg(Theme::surface())
                    .overflow_hidden()
                    .flex()
                    .items_center()
                    .justify_center()
                    .p(px(10.))
                    .child(render_checkerboard_backdrop())
                    .child(if !can_render_inline {
                        render_image_fallback_box("SVG vector preview unavailable — inspect XML source or Quick Look.")
                    } else {
                        img(abs_img)
                            .id(svg_id)
                            .w_full()
                            .max_h(px(180.))
                            .object_fit(ObjectFit::Contain)
                            .with_loading(|| {
                                div()
                                    .w_full()
                                    .h(px(96.))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .font_family(Theme::font_mono())
                                    .text_size(px(11.))
                                    .text_color(Theme::ink_muted())
                                    .child("Rendering SVG...")
                                    .into_any_element()
                            })
                            .with_fallback(|| {
                                render_image_fallback_box(
                                    "Could not render SVG inline — inspect XML source below or use Quick Look.",
                                )
                            })
                            .into_any_element()
                    }),
            )
            // Metadata + Quick Look action strip
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.))
                    .px(px(10.))
                    .py(px(8.))
                    .bg(Theme::paper())
                    .border_t_1()
                    .border_color(Theme::hairline())
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .child(
                                div()
                                    .px(px(5.))
                                    .py(px(1.))
                                    .bg(Theme::track())
                                    .font_family(Theme::font_mono())
                                    .text_size(px(10.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(Theme::ink_muted())
                                    .child("SVG"),
                            )
                            .child(
                                div()
                                    .font_family(Theme::font_mono())
                                    .text_size(px(11.))
                                    .text_color(Theme::ink_muted())
                                    .child(size_label),
                            ),
                    )
                    .child(
                        action_button(
                            SharedString::from(format!("preview-svg-ql-{}", file.id)),
                            native_preview_label(),
                            Some(ICON_EYE),
                            ButtonVariant::Secondary,
                        )
                        .paper_tooltip_with_shortcut(native_preview_tooltip(), "Space")
                        .on_click(cx.listener(move |this, _, window, cx| {
                            window.focus(&this.focus_handle, cx);
                            if abs_quick.exists() {
                                trigger_native_preview(&abs_quick, window, cx);
                            } else {
                                this.show_toast("File no longer exists on disk", true);
                                cx.notify();
                            }
                        })),
                    ),
            )
            // Compact line-numbered XML source inspection block
            .when(!xml_lines.is_empty(), |this| {
                this.child(
                    div()
                        .border_t_1()
                        .border_color(Theme::hairline())
                        .child(render_line_numbered_code_lines(
                            SharedString::from(format!("svg-xml-scroll-{}", file.id)),
                            "svg",
                            &xml_lines,
                            has_more_xml,
                        )),
                )
            })
    }

    fn render_markdown_preview(&self, file: &FileEntry, cx: &mut Context<Self>) -> impl IntoElement {
        let snippet = load_text_snippet(file);
        if snippet.is_binary_content {
            return self
                .render_media_document_card(file, MediaCategory::Binary, cx)
                .into_any_element();
        }
        if snippet.unreadable {
            return div()
                .w_full()
                .p(px(12.))
                .bg(Theme::paper())
                .border_1()
                .border_dashed()
                .border_color(Theme::rule())
                .text_size(px(Theme::TEXT_SM))
                .text_color(Theme::ink_muted())
                .child("File is currently unreadable on disk.")
                .into_any_element();
        }

        let doc = parse_markdown_preview(&snippet.text, snippet.truncated);
        let file_id = file.id;

        div()
            .w_full()
            .bg(Theme::paper())
            .border_1()
            .border_color(Theme::hairline())
            .flex()
            .flex_col()
            // Subtle YAML frontmatter summary header
            .when(!doc.frontmatter.is_empty(), |this| {
                this.child(
                    div()
                        .w_full()
                        .px(px(12.))
                        .py(px(8.))
                        .bg(Theme::surface())
                        .border_b_1()
                        .border_color(Theme::hairline())
                        .flex()
                        .flex_col()
                        .gap(px(3.))
                        .children(doc.frontmatter.iter().map(|field| {
                            div()
                                .flex()
                                .items_baseline()
                                .gap(px(8.))
                                .font_family(Theme::font_mono())
                                .text_size(px(11.))
                                .line_height(px(16.))
                                .child(
                                    div()
                                        .flex_shrink_0()
                                        .text_color(Theme::ink_subtle())
                                        .child(format!("{}:", field.key)),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .text_color(Theme::ink_muted())
                                        .child(field.value.clone()),
                                )
                        })),
                )
            })
            // Paper body
            .child(
                div()
                    .w_full()
                    .p(px(12.))
                    .flex()
                    .flex_col()
                    .gap(px(7.))
                    .when(doc.blocks.is_empty() && doc.frontmatter.is_empty(), |el| {
                        let empty_msg = if file.size_bytes == 0 {
                            "Empty Markdown note.".to_string()
                        } else {
                            format!("Whitespace-only note ({}).", file.formatted_size())
                        };
                        el.child(
                            div()
                                .text_size(px(Theme::TEXT_SM))
                                .text_color(Theme::ink_muted())
                                .child(empty_msg),
                        )
                    })
                    .children(doc.blocks.into_iter().enumerate().map(|(b_idx, block)| {
                        self.render_markdown_block(file_id, b_idx, block, file, cx)
                    })),
            )
            // Truncation footer notice
            .when(doc.truncated, |this| {
                this.child(
                    div()
                        .px(px(12.))
                        .py(px(6.))
                        .bg(Theme::surface())
                        .border_t_1()
                        .border_color(Theme::hairline())
                        .font_family(Theme::font_mono())
                        .text_size(px(11.))
                        .text_color(Theme::ink_muted())
                        .child(if cfg!(target_os = "macos") {
                            "Showing preview excerpt — press Space for full Quick Look."
                        } else {
                            "Showing preview excerpt — click Open Preview for full document."
                        }),
                )
            })
            .into_any_element()
    }

    fn render_markdown_block(
        &self,
        file_id: usize,
        block_idx: usize,
        block: MdBlock,
        file: &FileEntry,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        match block {
            MdBlock::Heading { level, text } => {
                let (font_size, line_h, weight, color, pt, bottom_rule) = match level {
                    1 => (16.0, 22.0, FontWeight::BOLD, Theme::ink(), 2.0, true),
                    2 => (14.5, 20.0, FontWeight::SEMIBOLD, Theme::ink(), 5.0, false),
                    3 => (13.5, 19.0, FontWeight::SEMIBOLD, Theme::ink(), 3.0, false),
                    _ => (
                        12.5,
                        18.0,
                        FontWeight::SEMIBOLD,
                        Theme::ink_muted(),
                        2.0,
                        false,
                    ),
                };
                let el_id =
                    SharedString::from(format!("md-h-{file_id}-{block_idx}"));
                div()
                    .w_full()
                    .pt(px(pt))
                    .when(bottom_rule, |el| {
                        el.pb(px(4.))
                            .border_b_1()
                            .border_color(Theme::hairline())
                    })
                    .text_size(px(font_size))
                    .line_height(px(line_h))
                    .font_weight(weight)
                    .text_color(color)
                    .child(self.render_inline_md_text(el_id, &text, file, cx))
                    .into_any_element()
            }
            MdBlock::Paragraph(text) => {
                let el_id =
                    SharedString::from(format!("md-p-{file_id}-{block_idx}"));
                div()
                    .w_full()
                    .text_size(px(Theme::TEXT_UI))
                    .line_height(px(20.))
                    .text_color(Theme::ink())
                    .child(self.render_inline_md_text(el_id, &text, file, cx))
                    .into_any_element()
            }
            MdBlock::BulletItem {
                depth,
                marker,
                text,
            } => {
                let el_id =
                    SharedString::from(format!("md-li-{file_id}-{block_idx}"));
                let marker_el = match marker {
                    ListMarker::Bullet => div()
                        .w(px(14.))
                        .flex_shrink_0()
                        .text_size(px(Theme::TEXT_UI))
                        .line_height(px(20.))
                        .text_color(Theme::ink_subtle())
                        .child("•")
                        .into_any_element(),
                    ListMarker::Number(n) => div()
                        .min_w(px(18.))
                        .flex_shrink_0()
                        .font_family(Theme::font_mono())
                        .text_size(px(11.5))
                        .line_height(px(20.))
                        .text_color(Theme::ink_subtle())
                        .child(format!("{n}."))
                        .into_any_element(),
                    ListMarker::TaskUnchecked => div()
                        .pt(px(4.))
                        .flex_shrink_0()
                        .child(
                            div()
                                .size(px(11.))
                                .border_1()
                                .border_dashed()
                                .border_color(Theme::rule())
                                .bg(Theme::paper()),
                        )
                        .into_any_element(),
                    ListMarker::TaskChecked => div()
                        .pt(px(4.))
                        .flex_shrink_0()
                        .child(
                            div()
                                .size(px(11.))
                                .border_1()
                                .border_color(Theme::ink())
                                .bg(Theme::ink())
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_size(px(8.))
                                .text_color(Theme::paper())
                                .child("✓"),
                        )
                        .into_any_element(),
                };

                div()
                    .w_full()
                    .pl(px((depth as f32) * 14.0))
                    .flex()
                    .items_start()
                    .gap(px(6.))
                    .child(marker_el)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(px(Theme::TEXT_UI))
                            .line_height(px(20.))
                            .text_color(Theme::ink())
                            .child(self.render_inline_md_text(el_id, &text, file, cx)),
                    )
                    .into_any_element()
            }
            MdBlock::Blockquote(lines) => div()
                .w_full()
                .border_l_2()
                .border_color(Theme::rule())
                .pl(px(10.))
                .py(px(2.))
                .flex()
                .flex_col()
                .gap(px(3.))
                .text_size(px(Theme::TEXT_UI))
                .line_height(px(19.))
                .text_color(Theme::ink_muted())
                .children(lines.into_iter().enumerate().map(|(l_idx, qline)| {
                    let el_id = SharedString::from(format!("md-q-{file_id}-{block_idx}-{l_idx}"));
                    div().w_full().child(if qline.is_empty() {
                        " ".into_any_element()
                    } else {
                        self.render_inline_md_text(el_id, &qline, file, cx)
                    })
                }))
                .into_any_element(),
            MdBlock::CodeBlock { lang, lines } => {
                // Square (`0px`) fenced code block on `#f7f8f9` with `1px` hairline
                div()
                    .w_full()
                    .bg(Theme::surface())
                    .border_1()
                    .border_color(Theme::hairline())
                    .flex()
                    .flex_col()
                    .when_some(lang, |el, lang_name| {
                        el.child(
                            div()
                                .px(px(10.))
                                .py(px(3.))
                                .border_b_1()
                                .border_color(Theme::hairline())
                                .font_family(Theme::font_mono())
                                .text_size(px(10.))
                                .text_color(Theme::ink_subtle())
                                .child(lang_name.to_ascii_uppercase()),
                        )
                    })
                    .child(
                        div()
                            .id(SharedString::from(format!(
                                "md-code-{file_id}-{block_idx}"
                            )))
                            .w_full()
                            .overflow_x_scroll()
                            .px(px(10.))
                            .py(px(8.))
                            .flex()
                            .flex_col()
                            .font_family(Theme::font_mono())
                            .text_size(px(11.5))
                            .line_height(px(17.))
                            .text_color(Theme::ink())
                            .children(lines.into_iter().map(|code_line| {
                                div().whitespace_nowrap().child(if code_line.is_empty() {
                                    " ".to_string()
                                } else {
                                    code_line.replace('\t', "    ")
                                })
                            })),
                    )
                    .into_any_element()
            }
            MdBlock::HorizontalRule => div()
                .w_full()
                .h(px(1.))
                .my(px(4.))
                .bg(Theme::rule())
                .into_any_element(),
        }
    }

    fn render_inline_md_text(
        &self,
        id: impl Into<ElementId>,
        text: &str,
        file: &FileEntry,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let parsed = parse_inline_markdown(text, &file.outgoing_links, Some(&self.vault));
        if parsed.plain.is_empty() {
            return div().child(" ").into_any_element();
        }

        let mut styled = StyledText::new(parsed.plain);
        if !parsed.highlights.is_empty() {
            styled = styled.with_highlights(parsed.highlights);
        }
        if !parsed.mono_ranges.is_empty() {
            styled = styled.with_font_family_overrides(parsed.mono_ranges);
        }

        if parsed.links.is_empty() {
            return styled.into_any_element();
        }

        let ranges: Vec<Range<usize>> = parsed.links.iter().map(|l| l.range.clone()).collect();
        let targets: Vec<(Option<usize>, Option<String>)> = parsed
            .links
            .iter()
            .map(|l| (l.resolved_file_id, l.unresolved_key.clone()))
            .collect();
        let weak_app = cx.entity().downgrade();

        InteractiveText::new(id, styled)
            .on_click(ranges, move |clicked_idx, window, cx| {
                if let Some((resolved_id, unresolved_key)) = targets.get(clicked_idx).cloned() {
                    let _ = weak_app.update(cx, |this, cx| {
                        window.focus(&this.focus_handle, cx);
                        if let Some(fid) = resolved_id {
                            this.select_file(fid, cx);
                        } else if let Some(key) = unresolved_key {
                            this.selection = Selection::Unresolved(key);
                            this.show_inspector = true;
                            cx.notify();
                        }
                    });
                }
            })
            .into_any_element()
    }

    fn render_code_preview(&self, file: &FileEntry, cx: &mut Context<Self>) -> impl IntoElement {
        let snippet = load_text_snippet(file);
        if snippet.is_binary_content {
            return self
                .render_media_document_card(file, MediaCategory::Binary, cx)
                .into_any_element();
        }
        if snippet.unreadable {
            return div()
                .w_full()
                .p(px(12.))
                .bg(Theme::paper())
                .border_1()
                .border_dashed()
                .border_color(Theme::rule())
                .text_size(px(Theme::TEXT_SM))
                .text_color(Theme::ink_muted())
                .child("File is currently unreadable on disk.")
                .into_any_element();
        }

        let all_lines: Vec<String> = snippet.text.lines().map(|l| l.to_string()).collect();
        let total_loaded = all_lines.len();
        let truncated = snippet.truncated || total_loaded > MAX_CODE_PREVIEW_LINES;
        let display_lines: Vec<String> = all_lines.into_iter().take(MAX_CODE_PREVIEW_LINES).collect();
        let lang_label = code_language_label(&file.ext, &file.name);
        let line_count_label = if display_lines.is_empty() {
            "0 lines".to_string()
        } else if truncated {
            format!("{}+ lines", display_lines.len())
        } else if display_lines.len() == 1 {
            "1 line".to_string()
        } else {
            format!("{} lines", display_lines.len())
        };

        div()
            .w_full()
            .bg(Theme::paper())
            .border_1()
            .border_color(Theme::hairline())
            .flex()
            .flex_col()
            // Quiet code sheet header strip
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .px(px(10.))
                    .py(px(6.))
                    .bg(Theme::surface())
                    .border_b_1()
                    .border_color(Theme::hairline())
                    .child(
                        div()
                            .font_family(Theme::font_mono())
                            .text_size(px(10.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(Theme::ink_muted())
                            .child(lang_label),
                    )
                    .child(
                        div()
                            .font_family(Theme::font_mono())
                            .text_size(px(10.5))
                            .text_color(Theme::ink_subtle())
                            .child(line_count_label),
                    ),
            )
            .child(if display_lines.is_empty() {
                let empty_msg = if file.size_bytes == 0 {
                    "Empty file.".to_string()
                } else {
                    format!("Whitespace-only file ({}).", file.formatted_size())
                };
                div()
                    .p(px(12.))
                    .text_size(px(Theme::TEXT_SM))
                    .text_color(Theme::ink_muted())
                    .child(empty_msg)
                    .into_any_element()
            } else {
                render_line_numbered_code_lines(
                    SharedString::from(format!("code-preview-scroll-{}", file.id)),
                    &file.ext,
                    &display_lines,
                    truncated,
                )
                .into_any_element()
            })
            .into_any_element()
    }

    fn render_media_document_card(
        &self,
        file: &FileEntry,
        category: MediaCategory,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let abs_quick = file.abs_path.clone();
        let abs_open = file.abs_path.clone();
        let ext_badge = if file.ext.is_empty() {
            "BIN".to_string()
        } else {
            file.ext.to_ascii_uppercase()
        };
        let kind_title = if file.ext.is_empty() || category == MediaCategory::Pdf {
            category.label().to_string()
        } else {
            format!("{} · {}", category.label(), ext_badge)
        };
        let primary_label = if cfg!(target_os = "macos") {
            "Quick Look (Space)"
        } else {
            "Open Preview"
        };
        let hint_copy = if cfg!(target_os = "macos") {
            "Press Space or click Quick Look to inspect natively via macOS Quick Look."
        } else {
            "Click Open Preview to inspect with your default system application."
        };

        // Square paper card (`0px` corners — Giấy UI Rule #1)
        div()
            .w_full()
            .bg(Theme::paper())
            .border_1()
            .border_color(Theme::hairline())
            .flex()
            .flex_col()
            // Top specimen header on quiet `#f7f8f9` paper surface
            .child(
                div()
                    .w_full()
                    .p(px(14.))
                    .bg(Theme::surface())
                    .border_b_1()
                    .border_color(Theme::hairline())
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        div()
                            .size(px(44.))
                            .bg(Theme::paper())
                            .border_1()
                            .border_color(Theme::hairline())
                            .flex()
                            .flex_col()
                            .items_center()
                            .justify_center()
                            .gap(px(2.))
                            .child(icon(ICON_FILE, 18.0, Theme::ink_muted()))
                            .child(
                                div()
                                    .font_family(Theme::font_mono())
                                    .text_size(px(9.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(Theme::ink_subtle())
                                    .child(ext_badge),
                            ),
                    )
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_size(px(Theme::TEXT_UI))
                            .text_color(Theme::ink())
                            .child(kind_title),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .font_family(Theme::font_mono())
                            .text_size(px(11.))
                            .text_color(Theme::ink_muted())
                            .child(file.formatted_size())
                            .child("·")
                            .child(file.formatted_modified()),
                    ),
            )
            // Rounded interactive controls inside the square paper card
            .child(
                div()
                    .w_full()
                    .p(px(12.))
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap(px(6.))
                            .child(
                                action_button(
                                    SharedString::from(format!("media-quick-look-{}", file.id)),
                                    primary_label,
                                    Some(ICON_EYE),
                                    ButtonVariant::Ink,
                                )
                                .paper_tooltip_with_shortcut(native_preview_tooltip(), "Space")
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    window.focus(&this.focus_handle, cx);
                                    if abs_quick.exists() {
                                        trigger_native_preview(&abs_quick, window, cx);
                                    } else {
                                        this.show_toast("File no longer exists on disk", true);
                                        cx.notify();
                                    }
                                })),
                            )
                            .child(
                                action_button(
                                    SharedString::from(format!("media-open-app-{}", file.id)),
                                    "Open in App",
                                    Some(ICON_EXTERNAL),
                                    ButtonVariant::Secondary,
                                )
                                .paper_tooltip("Open file with default system application")
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    window.focus(&this.focus_handle, cx);
                                    if abs_open.exists() {
                                        cx.open_with_system(&abs_open);
                                    } else {
                                        this.show_toast("File no longer exists on disk", true);
                                        cx.notify();
                                    }
                                })),
                            ),
                    )
                    .child(
                        div()
                            .text_size(px(11.))
                            .line_height(px(16.))
                            .text_color(Theme::ink_muted())
                            .child(hint_copy),
                    ),
            )
    }
}

// ── Shared Square Paper Preview Helpers ──────────────────────────────────────

/// Renders a quiet `#f7f8f9` / `#f0f1f3` paper checkerboard backdrop for transparent images & SVGs.
fn render_checkerboard_backdrop() -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            let cell = px(10.0);
            let dark = Theme::track();
            let cols = ((f32::from(bounds.size.width) / 10.0).ceil() as usize).min(80);
            let rows = ((f32::from(bounds.size.height) / 10.0).ceil() as usize).min(40);
            for r in 0..rows {
                for c in 0..cols {
                    if (r + c) % 2 == 1 {
                        let x = bounds.origin.x + cell * (c as f32);
                        let y = bounds.origin.y + cell * (r as f32);
                        let w = (bounds.right() - x).min(cell);
                        let h = (bounds.bottom() - y).min(cell);
                        if w > px(0.) && h > px(0.) {
                            window.paint_quad(fill(Bounds::new(point(x, y), size(w, h)), dark));
                        }
                    }
                }
            }
        },
    )
    .absolute()
    .inset_0()
    .size_full()
}

/// Graceful square dashed fallback box when an image/SVG is corrupt, empty, or oversized.
fn render_image_fallback_box(message: impl Into<SharedString>) -> AnyElement {
    div()
        .relative()
        .w_full()
        .min_h(px(96.))
        .p(px(12.))
        .bg(Theme::paper())
        .border_1()
        .border_dashed()
        .border_color(Theme::rule())
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(6.))
        .child(icon(ICON_FILE, 18.0, Theme::ink_muted()))
        .child(
            div()
                .text_size(px(Theme::TEXT_SM))
                .line_height(px(17.))
                .text_color(Theme::ink_muted())
                .child(message.into()),
        )
        .into_any_element()
}

/// Line-numbered monospace code surface matching `coder.css` `.t-tep__ma` (`#6c7178` right-aligned gutter).
fn render_line_numbered_code_lines(
    scroll_id: impl Into<ElementId>,
    ext: &str,
    lines: &[String],
    truncated: bool,
) -> impl IntoElement {
    let gutter_w = if lines.len() >= 100 { 38.0 } else { 32.0 };
    let ext_owned = ext.to_string();

    div()
        .flex()
        .flex_col()
        .w_full()
        .child(
            div()
                .id(scroll_id)
                .w_full()
                .overflow_x_scroll()
                .py(px(6.))
                .flex()
                .flex_col()
                .children(lines.iter().enumerate().map(|(idx, line)| {
                    let comment = is_comment_line(&ext_owned, line);
                    let display = if line.is_empty() {
                        " ".to_string()
                    } else {
                        line.replace('\t', "    ")
                    };
                    div()
                        .flex()
                        .items_start()
                        .min_h(px(18.))
                        .child(
                            div()
                                .w(px(gutter_w))
                                .flex_shrink_0()
                                .pr(px(8.))
                                .mr(px(8.))
                                .border_r_1()
                                .border_color(Theme::hairline())
                                .flex()
                                .justify_end()
                                .font_family(Theme::font_mono())
                                .text_size(px(11.))
                                .line_height(px(18.))
                                .text_color(Theme::ink_subtle())
                                .child(format!("{}", idx + 1)),
                        )
                        .child(
                            div()
                                .pr(px(10.))
                                .font_family(Theme::font_mono())
                                .text_size(px(11.5))
                                .line_height(px(18.))
                                .whitespace_nowrap()
                                .text_color(if comment {
                                    Theme::ink_subtle()
                                } else {
                                    Theme::ink()
                                })
                                .child(display),
                        )
                })),
        )
        .when(truncated, |this| {
            this.child(
                div()
                    .px(px(10.))
                    .py(px(6.))
                    .bg(Theme::surface())
                    .border_t_1()
                    .border_color(Theme::hairline())
                    .font_family(Theme::font_mono())
                    .text_size(px(11.))
                    .text_color(Theme::ink_muted())
                    .child(if cfg!(target_os = "macos") {
                        "Showing first lines — press Space for full Quick Look."
                    } else {
                        "Showing first lines — open file to view full source."
                    }),
            )
        })
}

// ── Unit Tests ───────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    fn mock_file(name: &str, ext: &str, is_markdown: bool, is_binary: bool) -> FileEntry {
        FileEntry {
            id: 0,
            rel_path: name.to_string(),
            abs_path: PathBuf::from(format!("/tmp/{name}")),
            name: name.to_string(),
            stem: name
                .strip_suffix(&format!(".{ext}"))
                .unwrap_or(name)
                .to_string(),
            folder: String::new(),
            ext: ext.to_string(),
            is_markdown,
            is_binary,
            size_bytes: 128,
            modified: None,
            title: name.to_string(),
            excerpt: String::new(),
            word_count: 0,
            headings: Vec::new(),
            tags: Vec::new(),
            outgoing_links: Vec::new(),
            backlinks: Vec::new(),
            preview_lines: Vec::new(),
        }
    }

    #[test]
    fn classifies_all_preview_kinds_accurately() {
        assert_eq!(
            classify_preview_kind(&mock_file("diagram.png", "png", false, true)),
            PreviewKind::Image
        );
        assert_eq!(
            classify_preview_kind(&mock_file("photo.webp", "webp", false, true)),
            PreviewKind::Image
        );
        assert_eq!(
            classify_preview_kind(&mock_file("logo.svg", "svg", false, false)),
            PreviewKind::Svg
        );
        assert_eq!(
            classify_preview_kind(&mock_file("README.md", "md", true, false)),
            PreviewKind::Markdown
        );
        assert_eq!(
            classify_preview_kind(&mock_file("main.rs", "rs", false, false)),
            PreviewKind::Code
        );
        assert_eq!(
            classify_preview_kind(&mock_file("Makefile", "", false, true)),
            PreviewKind::Code
        );
        assert_eq!(
            classify_preview_kind(&mock_file("spec.pdf", "pdf", false, true)),
            PreviewKind::MediaOrDocument(MediaCategory::Pdf)
        );
        assert_eq!(
            classify_preview_kind(&mock_file("demo.mp4", "mp4", false, true)),
            PreviewKind::MediaOrDocument(MediaCategory::Video)
        );
        assert_eq!(
            classify_preview_kind(&mock_file("clip.wav", "wav", false, true)),
            PreviewKind::MediaOrDocument(MediaCategory::Audio)
        );
        assert_eq!(
            classify_preview_kind(&mock_file("bundle.zip", "zip", false, true)),
            PreviewKind::MediaOrDocument(MediaCategory::Archive)
        );
        assert_eq!(
            classify_preview_kind(&mock_file("blob.dat", "dat", false, true)),
            PreviewKind::MediaOrDocument(MediaCategory::Binary)
        );
    }

    #[test]
    fn parses_markdown_frontmatter_hierarchy_lists_quotes_code_and_hr() {
        let md = r#"---
title: Paper Spec
tags: [ui, rust]
authors:
  - Alice
  - Bob
---

# Main Heading

Intro paragraph with **bold** and [[Force Graph]].

## Subheading
- First bullet
  - Nested item
- [ ] Pending task
- [x] Done task
1. Ordered item

> Quoted line one
> Quoted line two

```rust
fn main() {
    println!("hi");
}
```

---
"#;

        let parsed = parse_markdown_preview(md, false);
        assert_eq!(parsed.frontmatter.len(), 3);
        assert_eq!(parsed.frontmatter[0].key, "title");
        assert_eq!(parsed.frontmatter[0].value, "Paper Spec");
        assert_eq!(parsed.frontmatter[1].value, "ui, rust");
        assert_eq!(parsed.frontmatter[2].value, "Alice, Bob");

        assert!(matches!(
            &parsed.blocks[0],
            MdBlock::Heading { level: 1, text } if text == "Main Heading"
        ));
        assert!(matches!(&parsed.blocks[1], MdBlock::Paragraph(_)));
        assert!(matches!(
            &parsed.blocks[2],
            MdBlock::Heading { level: 2, text } if text == "Subheading"
        ));
        assert!(matches!(
            &parsed.blocks[3],
            MdBlock::BulletItem { depth: 0, marker: ListMarker::Bullet, text } if text == "First bullet"
        ));
        assert!(matches!(
            &parsed.blocks[4],
            MdBlock::BulletItem { depth: 1, marker: ListMarker::Bullet, text } if text == "Nested item"
        ));
        assert!(matches!(
            &parsed.blocks[5],
            MdBlock::BulletItem { marker: ListMarker::TaskUnchecked, .. }
        ));
        assert!(matches!(
            &parsed.blocks[6],
            MdBlock::BulletItem { marker: ListMarker::TaskChecked, .. }
        ));
        assert!(matches!(
            &parsed.blocks[7],
            MdBlock::BulletItem { marker: ListMarker::Number(1), .. }
        ));
        assert!(matches!(
            &parsed.blocks[8],
            MdBlock::Blockquote(lines) if lines.len() == 2
        ));
        assert!(matches!(
            &parsed.blocks[9],
            MdBlock::CodeBlock { lang: Some(l), lines } if l == "rust" && lines.len() == 3
        ));
        assert_eq!(parsed.blocks[10], MdBlock::HorizontalRule);
    }

    #[test]
    fn tokenizes_inline_markdown_and_wikilinks_with_valid_utf8_ranges() {
        let links = vec![
            ResolvedLink {
                target: "Design/Paper Rules".to_string(),
                alias: Some("Paper Rules".to_string()),
                is_embed: false,
                target_file: Some(3),
                unresolved_key: None,
            },
            ResolvedLink {
                target: "Unwritten Spec".to_string(),
                alias: None,
                is_embed: false,
                target_file: None,
                unresolved_key: Some("unwritten spec".to_string()),
            },
        ];

        let line = "Giấy **bold** `code()` → [[Design/Paper Rules|Paper Rules]] & [[Unwritten Spec]] *italic*";
        let parsed = parse_inline_markdown(line, &links, None);

        assert_eq!(
            parsed.plain,
            "Giấy bold code() → Paper Rules & Unwritten Spec italic"
        );
        assert_eq!(parsed.links.len(), 2);
        assert_eq!(parsed.links[0].resolved_file_id, Some(3));
        assert_eq!(&parsed.plain[parsed.links[0].range.clone()], "Paper Rules");
        assert_eq!(parsed.links[1].resolved_file_id, None);
        assert_eq!(
            parsed.links[1].unresolved_key.as_deref(),
            Some("unwritten spec")
        );
        assert_eq!(
            &parsed.plain[parsed.links[1].range.clone()],
            "Unwritten Spec"
        );

        // Verify all highlight & mono ranges are strictly sorted, non-overlapping, and UTF-8 safe.
        let mut prev_end = 0;
        for (r, _) in &parsed.highlights {
            assert!(r.start >= prev_end);
            assert!(r.start < r.end);
            assert!(parsed.plain.is_char_boundary(r.start));
            assert!(parsed.plain.is_char_boundary(r.end));
            prev_end = r.end;
        }
        assert_eq!(parsed.mono_ranges.len(), 1);
        assert_eq!(&parsed.plain[parsed.mono_ranges[0].0.clone()], "code()");
    }

    #[test]
    fn decodes_text_snippet_safely_on_utf8_boundary_and_binary_nul() {
        // Multi-byte UTF-8 char 'ế' (3 bytes: E1 BA BF) split right across cap
        let s = "abế";
        let raw = s.as_bytes();
        let decoded = decode_text_snippet(raw, 3);
        assert!(decoded.truncated);
        assert!(!decoded.is_binary_content);
        assert_eq!(decoded.text, "ab");

        // Binary NUL detection
        let bin = b"PNG\x00\x01\x02";
        let decoded_bin = decode_text_snippet(bin, 64);
        assert!(decoded_bin.is_binary_content);
    }

    #[test]
    fn classifies_google_workspace_stubs_and_extracts_url_domain() {
        for (name, ext) in [
            ("Roadmap.gdoc", "gdoc"),
            ("Budget.gsheet", "gsheet"),
            ("Deck.gslides", "gslides"),
            ("Diagram.gdraw", "gdraw"),
            ("Survey.gform", "gform"),
        ] {
            assert_eq!(
                classify_preview_kind(&mock_file(name, ext, false, true)),
                PreviewKind::GoogleWorkspace,
                "expected GoogleWorkspace preview for {name}"
            );
            assert_eq!(
                classify_preview_kind(&mock_file(name, ext, false, false)),
                PreviewKind::GoogleWorkspace,
                "expected GoogleWorkspace preview even when non-binary for {name}"
            );
        }

        assert_eq!(
            extract_url_domain("https://docs.google.com/document/d/abc123/edit?usp=drivesdk"),
            "docs.google.com"
        );
        assert_eq!(
            extract_url_domain("https://drive.google.com/open?id=xyz"),
            "drive.google.com"
        );
        assert_eq!(
            extract_url_domain("http://localhost:8080/callback"),
            "localhost"
        );
    }
}
