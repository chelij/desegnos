
use crate::native_files::now;
use serde::{Deserialize, Serialize};
use std::{
    fmt::{self, Write as _},
    fs, io,
    path::{Path, PathBuf},
    sync::{
        OnceLock,
        atomic::{AtomicBool, Ordering},
    },
};

use crate::data_location::DataDirectory;
use crate::release::REPOSITORY;
use crate::host::State;

const REPORT_DIRECTORY: &str = "crash-reports";
const PENDING_FILE: &str = "pending.json";
const RUNNING_FILE: &str = "running";
const ISSUE_LABEL: &str = "crash";
const MAX_URL_BYTES: usize = 7500;
const MAX_MESSAGE_BYTES: usize = 2000;
const MAX_LOCATION_BYTES: usize = 500;
const MAX_BACKTRACE_BYTES: usize = 8 * 1024;
const TRUNCATED: &str = "\n…truncated";

const KIND_PANIC: &str = "panic";
const KIND_UNEXPECTED: &str = "unexpected-exit";
const KIND_FRONTEND: &str = "frontend";

static DATA: OnceLock<PathBuf> = OnceLock::new();
static ENABLED: AtomicBool = AtomicBool::new(false);

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PendingReport {
    pub kind: String,
    pub version: String,
    pub os: String,
    pub arch: String,
    pub time: String,
    pub message: String,
    pub location: String,
    pub backtrace: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CrashReportView {
    pub kind: String,
    pub summary: String,
    pub body: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenFailure {
    message: String,
    url: Option<String>,
}

impl OpenFailure {
    fn plain(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            url: None,
        }
    }

    fn with_url(message: impl Into<String>, url: &str) -> Self {
        Self {
            message: message.into(),
            url: Some(url.to_owned()),
        }
    }
}

impl fmt::Display for OpenFailure {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.message)
    }
}

#[derive(Debug, Serialize, Deserialize)]
struct Marker {
    pid: u32,
    started_at: String,
}

impl PendingReport {
    fn new(kind: &str, message: &str, location: &str, backtrace: &str) -> Self {
        Self {
            kind: kind.to_owned(),
            version: env!("CARGO_PKG_VERSION").to_owned(),
            os: std::env::consts::OS.to_owned(),
            arch: std::env::consts::ARCH.to_owned(),
            time: now(),
            message: capped(&scrub_message(message), MAX_MESSAGE_BYTES),
            location: capped(&scrub_location(location), MAX_LOCATION_BYTES),
            backtrace: capped(&scrub_backtrace(backtrace), MAX_BACKTRACE_BYTES),
        }
    }
}

pub fn set_enabled(folder: &Path, enabled: bool) {
    ENABLED.store(enabled, Ordering::Relaxed);
    if enabled {
        let _ = install_start(folder).and_then(|()| write_marker(folder));
    } else {
        let _ = dismiss_at(folder);
        let _ = fs::remove_file(report_directory(folder).join(RUNNING_FILE));
    }
}

pub fn install_hook() {
    let default = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        if ENABLED.load(Ordering::Relaxed)
            && let Some(folder) = DATA.get()
        {
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                record_panic(folder, info);
            }));
        }
        default(info);
    }));
}

pub fn start(folder: &Path) {
    let _ = DATA.set(folder.to_owned());
    let enabled = crate::project_location::is_diagnostics_enabled(folder);
    ENABLED.store(enabled, Ordering::Relaxed);
    if !enabled {
        let _ = dismiss_at(folder);
        let _ = fs::remove_file(report_directory(folder).join(RUNNING_FILE));
        return;
    }
    if let Err(error) = begin_session_with(folder, process_alive) {
        eprintln!("Could not record the start of this session for crash detection: {error}");
    }
}

pub fn finish() {
    let Some(folder) = DATA.get() else {
        return;
    };
    let marker = report_directory(folder).join(RUNNING_FILE);
    if read_marker(&marker).is_some_and(|marker| marker.pid == std::process::id()) {
        let _ = fs::remove_file(marker);
    }
}

fn install_start(folder: &Path) -> io::Result<()> {
    fs::create_dir_all(report_directory(folder))
}

fn report_directory(folder: &Path) -> PathBuf {
    folder.join(REPORT_DIRECTORY)
}

fn pending_path(folder: &Path) -> PathBuf {
    report_directory(folder).join(PENDING_FILE)
}

fn record_panic(folder: &Path, info: &std::panic::PanicHookInfo<'_>) {
    let message = info
        .payload()
        .downcast_ref::<&str>()
        .copied()
        .or_else(|| info.payload().downcast_ref::<String>().map(String::as_str))
        .unwrap_or("Unknown error");
    let location = info
        .location()
        .map(|location| {
            format!(
                "{}:{}:{}",
                location.file(),
                location.line(),
                location.column()
            )
        })
        .unwrap_or_default();
    let backtrace = capture_backtrace();
    let report = PendingReport::new(KIND_PANIC, message, &location, &backtrace);
    let _ = install_start(folder);
    let _ = write_pending(folder, &report);
}

fn capture_backtrace() -> String {
    let backtrace = std::backtrace::Backtrace::force_capture();
    let mut writer = CappedString::new(MAX_BACKTRACE_BYTES.saturating_sub(TRUNCATED.len()));
    let _ = write!(writer, "{backtrace}");
    let mut value = writer.value;
    if writer.cut {
        value.push_str(TRUNCATED);
    }
    value
}

fn begin_session_with(folder: &Path, alive: impl Fn(u32) -> bool) -> io::Result<()> {
    install_start(folder)?;
    if settle_previous(folder, &alive)? {
        return Ok(());
    }
    write_marker(folder)
}

fn settle_previous(folder: &Path, alive: &dyn Fn(u32) -> bool) -> io::Result<bool> {
    let marker = report_directory(folder).join(RUNNING_FILE);
    let Some(previous) = read_marker(&marker) else {
        return Ok(false);
    };
    if previous.pid != std::process::id() && alive(previous.pid) {
        return Ok(true);
    }
    if !pending_path(folder).exists() {
        let report = PendingReport::new(KIND_UNEXPECTED, "Desegnos closed unexpectedly.", "", "");
        let _ = write_pending(folder, &report);
    }
    let _ = fs::remove_file(marker);
    Ok(false)
}

fn write_marker(folder: &Path) -> io::Result<()> {
    let marker = Marker {
        pid: std::process::id(),
        started_at: now(),
    };
    let bytes = serde_json::to_vec(&marker).map_err(io::Error::other)?;
    write_atomic(&report_directory(folder).join(RUNNING_FILE), &bytes)
}

fn read_marker(path: &Path) -> Option<Marker> {
    let bytes = fs::read(path).ok()?;
    serde_json::from_slice(&bytes).ok()
}

#[cfg(target_os = "linux")]
fn process_alive(pid: u32) -> bool {
    Path::new("/proc").join(pid.to_string()).exists()
}

#[cfg(not(target_os = "linux"))]
fn process_alive(_: u32) -> bool {
    true
}

fn read_report(folder: &Path) -> Option<PendingReport> {
    let bytes = fs::read(pending_path(folder)).ok()?;
    serde_json::from_slice(&bytes).ok()
}

fn write_pending(folder: &Path, report: &PendingReport) -> io::Result<()> {
    install_start(folder)?;
    let bytes = serde_json::to_vec(report).map_err(io::Error::other)?;
    write_atomic(&pending_path(folder), &bytes)
}

fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent)?;
    let temporary = parent.join(format!(".pending-{}.tmp", uuid::Uuid::new_v4()));
    fs::write(&temporary, bytes)?;
    #[cfg(windows)]
    if path.exists() {
        let _ = fs::remove_file(path);
    }
    let result = fs::rename(&temporary, path);
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result
}

fn capped(value: &str, limit: usize) -> String {
    if value.len() <= limit {
        return value.to_owned();
    }
    let mut end = limit;
    while !value.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}…", &value[..end])
}

struct CappedString {
    value: String,
    limit: usize,
    cut: bool,
}

impl CappedString {
    fn new(limit: usize) -> Self {
        Self {
            value: String::with_capacity(limit.min(1024)),
            limit,
            cut: false,
        }
    }
}

impl fmt::Write for CappedString {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        let room = self.limit.saturating_sub(self.value.len());
        if room == 0 {
            self.cut = true;
            return Ok(());
        }
        if text.len() <= room {
            self.value.push_str(text);
            return Ok(());
        }
        let mut end = room;
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        self.value.push_str(&text[..end]);
        self.cut = true;
        Ok(())
    }
}

fn view(report: &PendingReport) -> CrashReportView {
    CrashReportView {
        kind: report.kind.clone(),
        summary: summary(report),
        body: body(report),
    }
}

fn summary(report: &PendingReport) -> String {
    let scrubbed = scrub_message(&report.message);
    let first = scrubbed.lines().next().unwrap_or("").trim();
    let value = match report.kind.as_str() {
        KIND_UNEXPECTED => "Desegnos closed unexpectedly.".to_owned(),
        KIND_FRONTEND => format!("Editor error: {first}"),
        _ => format!("Crash: {first}"),
    };
    capped(&value, 120)
}

fn body(report: &PendingReport) -> String {
    let mut body = String::from("## Desegnos crash report\n\n");
    let _ = writeln!(body, "- Version: {}", report.version);
    let _ = writeln!(body, "- System: {} {}", report.os, report.arch);
    let _ = writeln!(body, "- Time: {}", report.time);
    let _ = writeln!(body, "- Kind: {}", kind_label(&report.kind));
    let _ = writeln!(body, "\n### What happened\n{}", scrub_message(&report.message));
    let location = scrub_location(&report.location);
    if !location.is_empty() {
        let _ = writeln!(body, "\n### Where\n{location}");
    }
    let backtrace = scrub_backtrace(&report.backtrace);
    if !backtrace.is_empty() {
        let _ = writeln!(body, "\n### Backtrace\n```\n{backtrace}\n```");
    }
    body
}

fn kind_label(kind: &str) -> &str {
    match kind {
        KIND_UNEXPECTED => "unexpected exit",
        KIND_FRONTEND => "editor error",
        _ => "crash",
    }
}

fn issue_url(report: &PendingReport) -> String {
    let title = format!("Desegnos crash: {}", summary(report));
    let fixed = format!(
        "{REPOSITORY}/issues/new?title={}&labels={}&body=",
        encode(&title),
        encode(ISSUE_LABEL)
    );
    let full = body(report);
    let fitted = fit_body(&fixed, &full);
    format!("{fixed}{}", encode(&fitted))
}

fn fit_body(fixed: &str, body: &str) -> String {
    if fixed.len() + encode(body).len() <= MAX_URL_BYTES {
        return body.to_owned();
    }
    let boundaries: Vec<usize> = body
        .char_indices()
        .map(|(index, _)| index)
        .chain(std::iter::once(body.len()))
        .collect();
    let mut low = 0;
    let mut high = boundaries.len() - 1;
    while low < high {
        let middle = (low + high).div_ceil(2);
        let trial = format!("{}{TRUNCATED}", &body[..boundaries[middle]]);
        if fixed.len() + encode(&trial).len() <= MAX_URL_BYTES {
            low = middle;
        } else {
            high = middle - 1;
        }
    }
    format!("{}{TRUNCATED}", &body[..boundaries[low]])
}

pub(crate) fn encode_query(value: &str) -> String {
    encode(value)
}

fn encode(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(byte as char);
        } else {
            let _ = write!(out, "%{byte:02X}");
        }
    }
    out
}

pub fn scrub(text: &str) -> String {
    let home = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(|value| value.to_string_lossy().into_owned())
        .filter(|value| !value.is_empty());
    let username = std::env::var("USER")
        .ok()
        .or_else(|| std::env::var("USERNAME").ok())
        .filter(|value| value.chars().count() >= 2)
        .or_else(|| {
            home.as_deref()
                .and_then(|home| Path::new(home).file_name())
                .map(|name| name.to_string_lossy().into_owned())
        });
    scrub_with(text, home.as_deref(), username.as_deref())
}

pub fn scrub_message(text: &str) -> String {
    let scrubbed = scrub(text);
    scrubbed
        .lines()
        .map(|line| {
            if has_ambiguous_path_fragment(line) {
                "<redacted>"
            } else {
                line
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn is_crate_rust_location(location: &str) -> bool {
    let trimmed = location.trim();
    if trimmed.is_empty()
        || trimmed.contains(char::is_whitespace)
        || trimmed.contains('\\')
        || trimmed.contains("..")
        || trimmed.contains("://")
    {
        return false;
    }
    let valid_prefix = trimmed.starts_with("src/")
        || (trimmed.starts_with("crates/desegnos-") && trimmed.contains("/src/"));
    if !valid_prefix {
        return false;
    }
    let base = strip_line_col_suffix(trimmed);
    base.to_ascii_lowercase().ends_with(".rs")
        && trimmed
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.' | b'/' | b':'))
}

pub fn scrub_location(text: &str) -> String {
    let trimmed = text.trim();
    if is_crate_rust_location(trimmed) {
        return trimmed.to_owned();
    }
    let scrubbed = scrub_message(trimmed);
    if scrubbed == "<redacted>" {
        String::new()
    } else {
        scrubbed
    }
}

pub fn scrub_backtrace(text: &str) -> String {
    let mut kept = Vec::new();
    for line in text.lines() {
        let candidate = redact_backtrace_at_line(line);
        let scrubbed = scrub(&candidate);
        let strict = is_stack_frame_line(line) || is_stack_frame_line(&scrubbed);
        if has_path_fragment(&scrubbed, strict) {
            continue;
        }
        kept.push(scrubbed);
    }
    kept.join("\n")
}

fn redact_backtrace_at_line(line: &str) -> String {
    let indent_len = line.len() - line.trim_start().len();
    let trimmed = &line[indent_len..];
    if let Some(rest) = trimmed.strip_prefix("at ") {
        let rest_trim = rest.trim();
        let lower = rest_trim.to_ascii_lowercase();
        if !rest.contains('(')
            && !rest.contains('@')
            && !lower.starts_with("http://")
            && !lower.starts_with("https://")
            && (rest.contains(['/', '\\'])
                || is_path_prefix(rest_trim)
                || lower.starts_with("file://")
                || ends_with_file_ext(rest_trim))
        {
            return format!("{}at <path>", &line[..indent_len]);
        }
    }
    line.to_owned()
}

fn is_stack_frame_line(line: &str) -> bool {
    let trimmed = line.trim_start();
    trimmed.starts_with("at ") || trimmed.contains('@')
}

fn url_has_extra_path(token: &str) -> bool {
    let lower = token.to_ascii_lowercase();
    let prefix_len = if lower.starts_with("http://") {
        7
    } else if lower.starts_with("https://") {
        8
    } else {
        return false;
    };
    token[prefix_len..].contains(['/', '\\', '?'])
}

pub(crate) fn has_ambiguous_path_fragment(text: &str) -> bool {
    has_path_fragment(text, false)
}

fn has_path_fragment(text: &str, strict_slashes: bool) -> bool {
    for raw in text.split_whitespace() {
        let token = raw.trim_matches(|c: char| {
            matches!(c, '"' | '\'' | '`' | '<' | '>' | '(' | ')' | '[' | ']' | '{' | '}' | ',' | ';' | ':' | '.' | '!' | '?')
        });
        if token.is_empty()
            || token == "<path>"
            || token == "<project>.desegnos"
            || token == "<file>"
        {
            continue;
        }
        if token.to_ascii_lowercase().starts_with("http://")
            || token.to_ascii_lowercase().starts_with("https://")
        {
            if url_has_extra_path(token) {
                return true;
            }
            continue;
        }
        if token.to_ascii_lowercase().starts_with("file://")
            || is_path_prefix(token)
            || token.contains('\\')
        {
            return true;
        }
        let lower = token.to_ascii_lowercase();
        if ends_with_file_ext(&lower) {
            return true;
        }
        if strict_slashes {
            if token.contains('/') {
                return true;
            }
        } else if token.matches('/').count() >= 2 {
            return true;
        }
    }
    false
}

fn scrub_with(text: &str, home: Option<&str>, username: Option<&str>) -> String {
    let mut value = text.to_owned();
    if let Some(home) = home {
        value = value.replace(home, "~");
        let alternate = home.replace('/', "\\");
        if alternate != home {
            value = value.replace(&alternate, "~");
        }
    }
    value = redact_file_urls(&value);
    value = redact_urls(&value);
    value = redact_quoted_paths(&value);
    value = redact_project_filenames(&value);
    value = redact_paths(&value);
    if let Some(username) = username {
        value = replace_word(&value, username, "<user>");
    }
    value = redact_emails(&value);
    value = redact_bearer(&value);
    value = redact_jwts(&value);
    value = redact_token_prefixes(&value);
    value = redact_named_secrets(&value);
    redact_long_runs(&value)
}

fn replace_word(text: &str, needle: &str, replacement: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    let boundary =
        |value: Option<char>| value.is_none_or(|value| !value.is_alphanumeric() && value != '_');
    while let Some(index) = rest.find(needle) {
        let after = rest[index + needle.len()..].chars().next();
        if boundary(rest[..index].chars().next_back()) && boundary(after) {
            out.push_str(&rest[..index]);
            out.push_str(replacement);
            rest = &rest[index + needle.len()..];
        } else {
            let end = index + needle.len();
            out.push_str(&rest[..end]);
            rest = &rest[end..];
        }
    }
    out.push_str(rest);
    out
}

fn is_path_prefix(text: &str) -> bool {
    let bytes = text.as_bytes();
    let Some(first) = bytes.first().copied() else {
        return false;
    };
    if first == b'~' && matches!(bytes.get(1), Some(b'/' | b'\\')) {
        return true;
    }
    if first == b'.'
        && (matches!(bytes.get(1), Some(b'/' | b'\\'))
            || (bytes.get(1) == Some(&b'.') && matches!(bytes.get(2), Some(b'/' | b'\\'))))
    {
        return true;
    }
    if first == b'/' && bytes.get(1) != Some(&b'/') {
        return true;
    }
    if first == b'\\' && bytes.get(1) == Some(&b'\\') && bytes.get(2).is_some_and(|b| !b.is_ascii_whitespace() && *b != b'\\') {
        return true;
    }
    first.is_ascii_alphabetic()
        && bytes.get(1) == Some(&b':')
        && matches!(bytes.get(2), Some(b'/' | b'\\'))
}

fn strip_line_col_suffix(mut value: &str) -> &str {
    while let Some((head, tail)) = value.rsplit_once(':') {
        if !tail.is_empty() && tail.bytes().all(|b| b.is_ascii_digit()) {
            value = head;
        } else {
            break;
        }
    }
    value
}

fn filename_placeholder(text: &str) -> Option<&'static str> {
    if text.contains(['/', '\\', '\n', '\r']) {
        return None;
    }
    let trimmed = text.trim();
    let without_line_col = strip_line_col_suffix(trimmed);
    if without_line_col.contains(':') || !ends_with_file_ext(trimmed) {
        return None;
    }
    let first_word = without_line_col
        .split_whitespace()
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase();
    if matches!(
        first_word.as_str(),
        "could" | "cannot" | "can't" | "couldn't" | "failed" | "error" | "unable" | "missing"
            | "invalid" | "corrupt" | "corrupted" | "reading" | "opening" | "saving" | "loading"
            | "importing" | "exporting"
    ) {
        return None;
    }
    Some(
        if without_line_col.to_ascii_lowercase().ends_with(".desegnos") {
            "<project>.desegnos"
        } else {
            "<file>"
        },
    )
}

fn is_paren_path_span(inner: &str) -> bool {
    let trimmed = inner.trim();
    if trimmed.is_empty() {
        return false;
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("http://") || lower.starts_with("https://") {
        return false;
    }
    if lower.starts_with("file://") || is_path_prefix(trimmed) {
        return true;
    }
    if trimmed.contains(['/', '\\']) && !trimmed.contains(" / ") && !trimmed.contains("://") {
        return trimmed.matches(['/', '\\']).count() >= 2
            || trimmed.contains(char::is_whitespace)
            || ends_with_file_ext(trimmed);
    }
    false
}

fn redact_file_urls(text: &str) -> String {
    let lower = text.to_ascii_lowercase();
    let mut out = String::with_capacity(text.len());
    let mut index = 0;
    let mut copied = 0;
    while index < text.len() {
        if lower[index..].starts_with("file://") {
            let mut end = index + 7;
            while end < text.len() {
                let byte = text.as_bytes()[end];
                if matches!(
                    byte,
                    b'\n' | b'\r' | b'"' | b'\'' | b'`' | b')' | b']' | b'}' | b'>' | b',' | b';'
                ) {
                    break;
                }
                end += 1;
            }
            // Trim trailing prose after an unquoted space if an extension appeared earlier.
            let candidate = &text[index..end];
            let trimmed_end = if let Some(ext_end) = find_file_ext_end_in_span(candidate) {
                index + ext_end
            } else {
                index + candidate.trim_end().len()
            };
            out.push_str(&text[copied..index]);
            out.push_str("<path>");
            copied = trimmed_end;
            index = trimmed_end;
        } else {
            index += text[index..].chars().next().map_or(1, char::len_utf8);
        }
    }
    out.push_str(&text[copied..]);
    out
}

fn find_file_ext_end_in_span(span: &str) -> Option<usize> {
    let mut best = None;
    let mut pos = 0;
    while pos < span.len() {
        while pos < span.len() && span.as_bytes()[pos].is_ascii_whitespace() {
            pos += 1;
        }
        let start = pos;
        while pos < span.len() && !span.as_bytes()[pos].is_ascii_whitespace() {
            pos += 1;
        }
        if pos > start {
            let word = span[start..pos].trim_end_matches([':', '.', '!', '?']);
            if ends_with_file_ext(word) {
                best = Some(start + word.len());
                break;
            }
        }
    }
    best
}

fn redact_quoted_paths(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < text.len() {
        let opener = bytes[i];
        if opener == b'(' {
            let mut j = i + 1;
            while j < text.len()
                && bytes[j] != b')'
                && bytes[j] != b'('
                && bytes[j] != b'\n'
                && bytes[j] != b'\r'
            {
                j += 1;
            }
            if j < text.len() && bytes[j] == b')' {
                let inner = &text[i + 1..j];
                if is_paren_path_span(inner) {
                    out.push_str("(<path>)");
                    i = j + 1;
                    continue;
                }
                if let Some(placeholder) = filename_placeholder(inner) {
                    out.push('(');
                    out.push_str(placeholder);
                    out.push(')');
                    i = j + 1;
                    continue;
                }
            }
        }
        let is_quote = match opener {
            b'"' => true,
            b'\'' | b'`' => {
                i == 0
                    || matches!(
                        bytes[i - 1],
                        b' ' | b'\t' | b'\n' | b'\r' | b'(' | b'[' | b'{' | b'=' | b':' | b',' | b';' | b'<'
                    )
            }
            _ => false,
        };
        if is_quote {
            let mut j = i + 1;
            while j < text.len() && bytes[j] != opener && bytes[j] != b'\n' && bytes[j] != b'\r' {
                j += 1;
            }
            if j < text.len() && bytes[j] == opener {
                let valid_close = opener == b'"'
                    || j + 1 == text.len()
                    || matches!(
                        bytes[j + 1],
                        b' ' | b'\t' | b'\n' | b'\r' | b'.' | b',' | b';' | b':' | b'!' | b'?'
                            | b')' | b']' | b'}' | b'>'
                    );
                if valid_close {
                    let inner = &text[i + 1..j];
                    if (is_path_prefix(inner) && !inner.to_ascii_lowercase().starts_with("http"))
                        || is_paren_path_span(inner)
                    {
                        out.push(opener as char);
                        out.push_str("<path>");
                        out.push(opener as char);
                        i = j + 1;
                        continue;
                    }
                    if let Some(placeholder) = filename_placeholder(inner) {
                        out.push(opener as char);
                        out.push_str(placeholder);
                        out.push(opener as char);
                        i = j + 1;
                        continue;
                    }
                }
            }
        }
        let ch = text[i..].chars().next().expect("in range");
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn ends_with_file_ext(token: &str) -> bool {
    let lower = token.to_ascii_lowercase();
    let base = strip_line_col_suffix(&lower);
    [
        ".desegnos", ".html", ".htm", ".css", ".scss", ".js", ".mjs", ".cjs", ".jsx", ".ts",
        ".tsx", ".json", ".wasm", ".map", ".png", ".jpg", ".jpeg", ".webp", ".avif", ".gif",
        ".svg", ".ico", ".pdf", ".zip", ".txt", ".md", ".toml", ".yaml", ".yml", ".rs", ".py",
        ".woff", ".woff2", ".ttf", ".otf",
    ]
    .iter()
    .any(|ext| base.len() > ext.len() && base.ends_with(ext))
}

fn is_sentence_boundary_word(word: &str) -> bool {
    matches!(
        word.to_ascii_lowercase().as_str(),
        "because" | "while" | "when" | "where" | "unless" | "until" | "is" | "was" | "are"
            | "were" | "be" | "been" | "could" | "cannot" | "can't" | "couldn't" | "failed"
            | "missing" | "invalid" | "unable" | "denied" | "not" | "hit"
    )
}

fn is_filename_lead_stop_word(word: &str) -> bool {
    is_sentence_boundary_word(word)
        || matches!(
            word.to_ascii_lowercase().as_str(),
            "open" | "opening" | "opened" | "read" | "reading" | "save" | "saving" | "saved"
                | "load" | "loading" | "loaded" | "import" | "importing" | "imported" | "export"
                | "exporting" | "exported" | "delete" | "deleting" | "deleted" | "find"
                | "finding" | "found" | "create" | "creating" | "created" | "edit" | "editing"
                | "edited" | "close" | "closing" | "closed" | "error" | "corrupt" | "corrupted"
                | "file" | "project" | "path" | "document" | "named" | "called" | "has"
                | "have" | "had" | "can" | "will" | "would" | "should" | "into" | "onto"
                | "from" | "with" | "see" | "via" | "using" | "plus"
        )
}

fn redact_paths(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut index = 0;
    let mut copied = 0;
    while index < text.len() {
        if let Some(end) = path_at(text, bytes, index) {
            out.push_str(&text[copied..index]);
            out.push_str("<path>");
            copied = end;
            index = end;
        } else {
            index += text[index..].chars().next().map_or(1, char::len_utf8);
        }
    }
    out.push_str(&text[copied..]);
    out
}

fn is_placeholder_token(token: &str) -> bool {
    matches!(token, "<path>" | "<file>" | "<project>.desegnos" | "<user>")
}

fn redact_project_filenames(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut tokens: Vec<(usize, usize)> = Vec::new();
    let mut i = 0;
    while i < text.len() {
        if bytes[i].is_ascii_whitespace()
            || matches!(
                bytes[i],
                b'"' | b'\'' | b'`' | b'<' | b'>' | b'(' | b')' | b'[' | b']' | b'{' | b'}' | b',' | b';' | b'|' | b'@'
            )
        {
            i += text[i..].chars().next().map_or(1, char::len_utf8);
            continue;
        }
        let start = i;
        while i < text.len()
            && !bytes[i].is_ascii_whitespace()
            && !matches!(
                bytes[i],
                b'"' | b'\'' | b'`' | b'<' | b'>' | b'(' | b')' | b'[' | b']' | b'{' | b'}' | b',' | b';' | b'|' | b'@'
            )
        {
            i += 1;
        }
        tokens.push((start, i));
    }
    let mut spans: Vec<(usize, usize, &'static str)> = Vec::new();
    for (idx, &(start, end)) in tokens.iter().enumerate() {
        let token = &text[start..end];
        let trimmed = token.trim_end_matches([':', '.', '!', '?']);
        let lower = trimmed.to_ascii_lowercase();
        let base = strip_line_col_suffix(&lower);
        let is_project = base.ends_with(".desegnos") && base.len() > ".desegnos".len();
        let is_file = !is_project && ends_with_file_ext(&lower);
        if is_project || is_file {
            let mut span_start = start;
            let mut back = idx;
            let mut words = 0;
            while back > 0 && words < 8 {
                let current_head = &text[span_start..end];
                if is_path_prefix(current_head) {
                    break;
                }
                let (prev_start, prev_end) = tokens[back - 1];
                let gap = &text[prev_end..span_start];
                if gap.is_empty() || !gap.bytes().all(|b| b == b' ') {
                    break;
                }
                let prev = &text[prev_start..prev_end];
                let prev_trimmed = prev.trim_end_matches([':', '.', '!', '?']);
                if prev.ends_with([':', '.', ';', ',', '!', '?'])
                    || is_placeholder_token(prev)
                    || ends_with_file_ext(prev_trimmed)
                    || is_filename_lead_stop_word(prev)
                {
                    break;
                }
                let prev_lower = prev.to_ascii_lowercase();
                if matches!(prev_lower.as_str(), "for" | "of" | "in" | "on" | "at" | "to" | "by" | "and" | "or" | "the" | "a" | "an") {
                    // Only include a preposition/article inside the filename if there is a
                    // non-stopword filename token immediately before it (e.g. "Designs for Print.webp").
                    let has_earlier_word = back >= 2 && {
                        let (e_start, e_end) = tokens[back - 2];
                        let e_gap = &text[e_end..prev_start];
                        let e_word = &text[e_start..e_end];
                        let e_trimmed = e_word.trim_end_matches([':', '.', '!', '?']);
                        !e_gap.is_empty()
                            && e_gap.bytes().all(|b| b == b' ')
                            && !e_word.ends_with([':', '.', ';', ',', '!', '?'])
                            && !is_placeholder_token(e_word)
                            && !ends_with_file_ext(e_trimmed)
                            && !is_filename_lead_stop_word(e_word)
                    };
                    if !has_earlier_word {
                        break;
                    }
                }
                span_start = prev_start;
                back -= 1;
                words += 1;
            }
            let replace_end = start + trimmed.len();
            if spans.last().is_none_or(|(_, prev_end, _)| span_start >= *prev_end) {
                let matched = &text[span_start..replace_end];
                let replacement = if matched.contains(['/', '\\']) || is_path_prefix(matched) {
                    "<path>"
                } else if is_project {
                    "<project>.desegnos"
                } else {
                    "<file>"
                };
                spans.push((span_start, replace_end, replacement));
            }
        }
    }
    let mut out = String::with_capacity(text.len());
    let mut copied = 0;
    for (start, end, replacement) in spans {
        out.push_str(&text[copied..start]);
        out.push_str(replacement);
        copied = end;
    }
    out.push_str(&text[copied..]);
    out
}

fn path_at(text: &str, bytes: &[u8], index: usize) -> Option<usize> {
    if index > 0 {
        let previous = bytes[index - 1];
        if !matches!(
            previous,
            b' ' | b'\t'
                | b'\n'
                | b'\r'
                | b'"'
                | b'\''
                | b'`'
                | b'('
                | b'['
                | b'{'
                | b'='
                | b','
                | b';'
                | b':'
                | b'<'
                | b'>'
                | b'@'
        ) {
            return None;
        }
    }
    let scan_word_end = |mut pos: usize| -> usize {
        while pos < text.len() {
            let byte = bytes[pos];
            if byte.is_ascii_whitespace()
                || matches!(
                    byte,
                    b'"' | b'\''
                        | b'`'
                        | b'<'
                        | b'>'
                        | b'('
                        | b')'
                        | b'['
                        | b']'
                        | b'{'
                        | b'}'
                        | b','
                        | b';'
                        | b'|'
                )
            {
                break;
            }
            pos += 1;
        }
        pos
    };
    let start = text[index..].chars().next()?;
    let home_path = start == '~' && matches!(bytes.get(index + 1), Some(b'/' | b'\\'));
    let relative = start == '.'
        && (matches!(bytes.get(index + 1), Some(b'/' | b'\\'))
            || (bytes.get(index + 1) == Some(&b'.')
                && matches!(bytes.get(index + 2), Some(b'/' | b'\\'))));
    let absolute = start == '/';
    let unc = start == '\\'
        && bytes.get(index + 1) == Some(&b'\\')
        && bytes
            .get(index + 2)
            .is_some_and(|b| !b.is_ascii_whitespace() && *b != b'\\');
    let windows = start.is_ascii_alphabetic()
        && bytes.get(index + 1) == Some(&b':')
        && matches!(bytes.get(index + 2), Some(b'/' | b'\\'));
    let mut end = scan_word_end(index);
    let first_word = &text[index..end];
    let bare_relative = !home_path
        && !relative
        && !absolute
        && !unc
        && !windows
        && start.is_ascii_alphanumeric()
        && !first_word.contains("://")
        && !first_word.to_ascii_lowercase().starts_with("http:")
        && !first_word.to_ascii_lowercase().starts_with("https:")
        && first_word.split(['/', '\\']).filter(|part| !part.is_empty()).count() >= 2
        && !first_word.ends_with(['/', '\\']);
    if !home_path && !relative && !absolute && !unc && !windows && !bare_relative {
        return None;
    }
    if absolute {
        if text[..index].to_ascii_lowercase().ends_with("http:")
            || text[..index].to_ascii_lowercase().ends_with("https:")
        {
            return None;
        }
        if bytes.get(index + 1) == Some(&b'/') {
            return None;
        }
    }
    let initial_trimmed = first_word.trim_end_matches([':', '.', '!', '?']);
    if ends_with_file_ext(initial_trimmed) {
        if first_word.ends_with(':') {
            end = index + initial_trimmed.len();
        }
        let token = &text[index..end];
        let separators = token.matches(['/', '\\']).count();
        return (separators >= 2 || ((home_path || relative || unc || bare_relative) && separators >= 1))
            .then_some(end);
    }
    let mut cursor = end;
    let mut lookahead_words = 0;
    while cursor < text.len() && lookahead_words < 12 {
        let mut ws = cursor;
        while ws < text.len() && bytes[ws] == b' ' {
            ws += 1;
        }
        if ws == cursor || ws >= text.len() {
            break;
        }
        let w_end = scan_word_end(ws);
        if w_end == ws {
            break;
        }
        let word = &text[ws..w_end];
        let lower = word.to_ascii_lowercase();
        if is_path_prefix(word)
            || lower.starts_with("http://")
            || lower.starts_with("https://")
            || lower.starts_with("file://")
            || is_sentence_boundary_word(word.trim_end_matches([':', '.', ';', ',', '!', '?']))
        {
            break;
        }
        let trimmed = word.trim_end_matches([':', '.', '!', '?']);
        let trimmed_end = ws + trimmed.len();
        let has_sep = trimmed.contains(['/', '\\']);
        let has_ext = ends_with_file_ext(trimmed);
        if has_sep || has_ext {
            end = if has_ext && word.ends_with(':') {
                trimmed_end
            } else {
                w_end
            };
            lookahead_words = 0;
            if has_ext || (word.ends_with([':', '.', ';', ',', '!', '?']) && !word.ends_with('/')) {
                break;
            }
        } else if word.ends_with(':') && bytes.get(w_end).is_none_or(|b| b.is_ascii_whitespace()) {
            // Final segment before `: <error message>` (e.g. `/tmp/Designs for Print/Final Folder: missing`)
            end = trimmed_end;
            break;
        } else {
            lookahead_words += 1;
        }
        cursor = w_end;
    }
    let token = &text[index..end];
    let separators = token.matches(['/', '\\']).count();
    let trimmed_token = token.trim_end_matches([':', '.', '!', '?']);
    (separators >= 2
        || ((home_path || relative || unc) && separators >= 1)
        || (bare_relative && separators >= 1 && ends_with_file_ext(trimmed_token)))
    .then_some(end)
}

fn redact_urls(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut index = 0;
    while index < text.len() {
        if let Some((scheme, authority_end, token_end)) = url_at(text, index) {
            out.push_str(scheme);
            out.push_str("://");
            let authority = &text[index + scheme.len() + 3..authority_end];
            let host = authority.rsplit('@').next().unwrap_or(authority);
            out.push_str(if host.is_empty() {
                "<redacted-host>"
            } else {
                host
            });
            index = token_end;
        } else {
            let character = text[index..].chars().next().expect("in range");
            out.push(character);
            index += character.len_utf8();
        }
    }
    out
}

fn url_at(text: &str, index: usize) -> Option<(&'static str, usize, usize)> {
    let bytes = &text.as_bytes()[index..];
    let scheme = if bytes.len() >= 7 && bytes[..7].eq_ignore_ascii_case(b"http://") {
        "http"
    } else if bytes.len() >= 8 && bytes[..8].eq_ignore_ascii_case(b"https://") {
        "https"
    } else {
        return None;
    };
    let start = index + scheme.len() + 3;
    let all = text.as_bytes();
    let mut authority_end = start;
    while authority_end < all.len() {
        let byte = all[authority_end];
        if byte.is_ascii_whitespace()
            || matches!(
                byte,
                b'/' | b'?' | b'#' | b'"' | b'\'' | b'<' | b'>' | b'(' | b')' | b'[' | b']' | b'`'
            )
        {
            break;
        }
        authority_end += 1;
    }
    let mut token_end = authority_end;
    while token_end < all.len() {
        let byte = all[token_end];
        if byte.is_ascii_whitespace()
            || matches!(byte, b'"' | b'\'' | b'<' | b'>' | b')' | b']' | b'`')
        {
            break;
        }
        token_end += 1;
    }
    Some((scheme, authority_end, token_end))
}

fn redact_emails(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut index = 0;
    let mut copied = 0;
    while index < text.len() {
        if bytes[index] == b'@' {
            let mut start = index;
            while start > 0 && is_email_local(bytes[start - 1]) {
                start -= 1;
            }
            let mut end = index + 1;
            while end < bytes.len() && is_email_domain(bytes[end]) {
                end += 1;
            }
            let domain = &bytes[index + 1..end];
            if start < index && domain.contains(&b'.') && !domain.starts_with(b".") {
                out.push_str(&text[copied..start]);
                out.push_str("<email>");
                copied = end;
                index = end;
                continue;
            }
        }
        index += 1;
    }
    out.push_str(&text[copied..]);
    out
}

fn is_email_local(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'%' | b'+' | b'-')
}

fn is_email_domain(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-')
}

fn redact_bearer(text: &str) -> String {
    redact_keyword_token(text, "bearer", "Bearer <token>")
}

fn redact_keyword_token(text: &str, keyword: &str, replacement: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut index = 0;
    let mut copied = 0;
    while index + keyword.len() <= text.len() {
        if !bytes[index..index + keyword.len()].eq_ignore_ascii_case(keyword.as_bytes()) {
            index += 1;
            continue;
        }
        let before = text[..index].chars().next_back();
        let after_word = index + keyword.len();
        if before.is_some_and(|value| value.is_alphanumeric() || value == '_') {
            index += 1;
            continue;
        }
        let mut token_start = after_word;
        while token_start < bytes.len() && bytes[token_start].is_ascii_whitespace() {
            token_start += 1;
        }
        if token_start == after_word {
            index += 1;
            continue;
        }
        let mut end = token_start;
        while end < bytes.len() && is_token_byte(bytes[end]) {
            end += 1;
        }
        if end == token_start {
            index += 1;
            continue;
        }
        out.push_str(&text[copied..index]);
        out.push_str(replacement);
        copied = end;
        index = end;
    }
    out.push_str(&text[copied..]);
    out
}

fn is_token_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-' | b'~' | b'+' | b'/' | b'=')
}

fn redact_jwts(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut index = 0;
    let mut copied = 0;
    while index < text.len() {
        if bytes[index..].starts_with(b"eyJ") {
            let mut end = index;
            let mut dots = 0;
            while end < bytes.len()
                && (bytes[end].is_ascii_alphanumeric() || matches!(bytes[end], b'.' | b'-' | b'_'))
            {
                if bytes[end] == b'.' {
                    dots += 1;
                }
                end += 1;
            }
            if end - index >= 20 && dots >= 2 {
                out.push_str(&text[copied..index]);
                out.push_str("<token>");
                copied = end;
                index = end;
                continue;
            }
        }
        index += 1;
    }
    out.push_str(&text[copied..]);
    out
}

fn redact_token_prefixes(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut index = 0;
    let mut copied = 0;
    while index < text.len() {
        if let Some(prefix) = desegnos_ai::redact::TOKEN_PREFIXES
            .iter()
            .find(|prefix| bytes[index..].starts_with(prefix.as_bytes()))
        {
            let mut end = index + prefix.len();
            while end < bytes.len()
                && (bytes[end].is_ascii_alphanumeric() || matches!(bytes[end], b'_' | b'-'))
            {
                end += 1;
            }
            if end - index >= prefix.len() + 10 {
                out.push_str(&text[copied..index]);
                out.push_str("<key>");
                copied = end;
                index = end;
                continue;
            }
        }
        index += 1;
    }
    out.push_str(&text[copied..]);
    out
}

fn redact_named_secrets(text: &str) -> String {
    let mut value = text.to_owned();
    let generic = ["secret", "token", "key"];
    for name in desegnos_ai::redact::SECRET_NAMES
        .into_iter()
        .filter(|name| !matches!(*name, "bearer" | "authorization"))
        .chain(generic)
    {
        value = redact_parameter(&value, name);
    }
    value
}

fn redact_parameter(text: &str, name: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut index = 0;
    let mut copied = 0;
    while index + name.len() <= text.len() {
        if !bytes[index..index + name.len()].eq_ignore_ascii_case(name.as_bytes()) {
            index += 1;
            continue;
        }
        let before = text[..index].chars().next_back();
        if before.is_some_and(|value| value.is_alphanumeric() || value == '_') {
            index += 1;
            continue;
        }
        let mut equals = index + name.len();
        while equals < bytes.len() && bytes[equals] == b' ' {
            equals += 1;
        }
        if !matches!(bytes.get(equals), Some(b'=' | b':')) {
            index += 1;
            continue;
        }
        let mut end = equals + 1;
        while end < bytes.len() && bytes[end] == b' ' {
            end += 1;
        }
        let value_start = end;
        while end < bytes.len()
            && !bytes[end].is_ascii_whitespace()
            && !matches!(
                bytes[end],
                b'&' | b'"' | b'\'' | b'<' | b'>' | b'#' | b',' | b';'
            )
        {
            end += 1;
        }
        if end == value_start {
            index += 1;
            continue;
        }
        out.push_str(&text[copied..index]);
        out.push_str(name);
        out.push_str("=<redacted>");
        copied = end;
        index = end;
    }
    out.push_str(&text[copied..]);
    out
}

fn redact_long_runs(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut index = 0;
    let mut copied = 0;
    while index < text.len() {
        if is_run_byte(bytes[index]) {
            let mut end = index;
            while end < bytes.len() && is_run_byte(bytes[end]) {
                end += 1;
            }
            if end - index >= 32 {
                out.push_str(&text[copied..index]);
                out.push_str("<redacted>");
                copied = end;
            }
            index = end;
        } else {
            index += 1;
        }
    }
    out.push_str(&text[copied..]);
    out
}

fn is_run_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'+' | b'/' | b'=' | b'_' | b'-')
}

pub fn pending_at(folder: &Path) -> Option<CrashReportView> {
    read_report(folder).as_ref().map(view)
}

pub fn dismiss_at(folder: &Path) -> io::Result<()> {
    match fs::remove_file(pending_path(folder)) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

pub fn open_at(folder: &Path) -> Result<(), OpenFailure> {
    let Some(report) = read_report(folder) else {
        return Err(OpenFailure::plain("There is no crash report to send."));
    };
    let url = issue_url(&report);
    crate::system_open::open(&url).map_err(|_| {
        OpenFailure::with_url(
            "Couldn't open your browser. Copy this address to report the crash.",
            &url,
        )
    })?;
    let _ = dismiss_at(folder);
    Ok(())
}

fn record_frontend_at(folder: &Path, message: &str, stack: &str) -> io::Result<()> {
    let report = PendingReport::new(KIND_FRONTEND, message, "", stack);
    write_pending(folder, &report)
}

pub fn pending_crash_report(data: State<'_, DataDirectory>) -> Option<CrashReportView> {
    crate::project_location::is_diagnostics_enabled(data.path())
        .then(|| pending_at(data.path()))
        .flatten()
}

pub fn dismiss_crash_report(
    data: State<'_, DataDirectory>,
) -> Result<(), crate::native_error::NativeFailure> {
    crate::native_error::NativeErrorKind::Command.run(|| -> Result<(), String> {
        dismiss_at(data.path()).map_err(|_| {
            "The crash report could not be removed. Check that Desegnos can write its data folder."
                .to_owned()
        })
    })
}

pub fn open_crash_report(
    data: State<'_, DataDirectory>,
) -> Result<(), crate::native_error::NativeFailure> {
    open_at(data.path()).map_err(crate::native_error::NativeErrorKind::Command.failure())
}

pub fn record_frontend_crash(
    data: State<'_, DataDirectory>,
    message: String,
    stack: String,
) -> Result<(), crate::native_error::NativeFailure> {
    crate::native_error::NativeErrorKind::Command.run(|| -> Result<(), String> {
        if !crate::project_location::is_diagnostics_enabled(data.path()) {
            return Ok(());
        }
        record_frontend_at(
            data.path(),
            &capped(&message, MAX_MESSAGE_BYTES),
            &capped(&stack, MAX_BACKTRACE_BYTES),
        )
        .map_err(|_| {
            "The crash report could not be saved. Check that Desegnos can write its data folder."
                .to_owned()
        })
    })
}

include!(concat!(env!("OUT_DIR"), "/gpui_rpc_crash_report.rs"));

#[cfg(test)]
mod tests {
    use super::*;

    struct Temp(PathBuf);

    impl Temp {
        fn new() -> Self {
            let path = std::env::temp_dir()
                .join(format!("desegnos-crash-report-{}", uuid::Uuid::new_v4()));
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn sample() -> PendingReport {
        PendingReport::new(
            KIND_PANIC,
            "It broke",
            "src/main.rs:1:2",
            "frame one\nframe two",
        )
    }

    #[test]
    fn home_paths_usernames_and_project_paths_are_removed() {
        let text = "alice hit /home/alice/Projects/site/index.html:12 and ~/Projects/app/main.ts plus /home/alice/.config/desegnos and ./stealth-launch.desegnos or standalone.desegnos";
        let scrubbed = scrub_with(text, Some("/home/alice"), Some("alice"));
        assert!(!scrubbed.contains("/home/alice"), "{scrubbed}");
        assert!(!scrubbed.contains("alice"), "{scrubbed}");
        assert!(!scrubbed.contains("index.html"), "{scrubbed}");
        assert!(!scrubbed.contains("main.ts"), "{scrubbed}");
        assert!(!scrubbed.contains("Projects/site"), "{scrubbed}");
        assert!(!scrubbed.contains("stealth-launch"), "{scrubbed}");
        assert!(!scrubbed.contains("standalone"), "{scrubbed}");
        assert!(scrubbed.contains("<path>"), "{scrubbed}");
        assert!(scrubbed.contains("<project>.desegnos"), "{scrubbed}");
    }

    #[test]
    fn diagnostics_opt_in_gates_startup_recording_and_scrubs_basenames() {
        let temp = Temp::new();
        // Clean install (no project-settings.json): off by default, writes nothing.
        fs::create_dir_all(report_directory(&temp.0)).unwrap();
        fs::write(
            report_directory(&temp.0).join(RUNNING_FILE),
            br#"{"pid":999999,"started_at":"before"}"#,
        )
        .unwrap();
        start(&temp.0);
        assert!(pending_at(&temp.0).is_none());
        assert!(!report_directory(&temp.0).join(RUNNING_FILE).exists());

        // Explicit opt-out: writes nothing.
        fs::write(
            temp.0.join("project-settings.json"),
            r#"{"diagnosticsOptIn":false}"#,
        )
        .unwrap();
        start(&temp.0);
        assert!(pending_at(&temp.0).is_none());

        // Opt-in enabled: records scrubbed report with basenames and secrets completely absent.
        fs::write(
            temp.0.join("project-settings.json"),
            r#"{"diagnosticsOptIn":true}"#,
        )
        .unwrap();
        start(&temp.0);
        let report = PendingReport::new(
            KIND_PANIC,
            "Failed reading /home/alice/Clients/stealth-launch.desegnos and ./stealth-launch.desegnos with sk-test-secret12345",
            "crates/desegnos-desktop/src/lib.rs:10:4",
            "0: frame",
        );
        let rendered = view(&report);
        assert!(!rendered.summary.contains("stealth-launch"), "{}", rendered.summary);
        assert!(!rendered.summary.contains("sk-test-secret12345"), "{}", rendered.summary);
        assert!(!rendered.body.contains("stealth-launch"), "{}", rendered.body);
        assert!(!rendered.body.contains("sk-test-secret12345"), "{}", rendered.body);
        assert!(rendered.body.contains("crates/desegnos-desktop/src/lib.rs:10:4"), "{}", rendered.body);

        // Opting back out clears pending reports and marker.
        set_enabled(&temp.0, false);
        assert!(pending_at(&temp.0).is_none());
    }

    #[test]
    fn quoted_and_unquoted_paths_with_spaces_leave_no_fragments_on_linux_and_windows() {
        let cases = [
            (
                r#"Could not import "/tmp/Client Mockup/April Draft.desegnos""#,
                &["Client", "Mockup", "April", "Draft", ".desegnos"][..],
            ),
            (
                "Could not import /tmp/Client Mockup/April Draft.desegnos: missing",
                &["Client", "Mockup", "April", "Draft", ".desegnos"],
            ),
            (
                r#"Could not import "C:\Users\Alice Smith\Client Mockup\April Draft.desegnos""#,
                &["Users", "Alice", "Smith", "Client", "Mockup", "April", "Draft", ".desegnos"],
            ),
            (
                r"Could not import C:\Users\Alice Smith\Client Mockup\April Draft.desegnos because it is locked",
                &["Users", "Alice", "Smith", "Client", "Mockup", "April", "Draft", ".desegnos"],
            ),
            (
                r#"Could not open "Client Mockup.desegnos""#,
                &["Client", "Mockup"],
            ),
            (
                "Could not open Client Mockup.desegnos: invalid format",
                &["Client", "Mockup"],
            ),
            (
                "Could not read ~/My Designs/Hero Banner.png in layout",
                &["Designs", "Hero", "Banner"],
            ),
            (
                "Could not import /tmp/Designs for Print/Final Artwork.webp: missing",
                &["Designs", "Print", "Final", "Artwork", ".webp"],
            ),
            (
                "Could not import /tmp/Designs for Print/Final Folder: missing",
                &["Designs", "Print", "Final", "Folder"],
            ),
            (
                "Could not import Final Artwork for Print.webp: invalid image",
                &["Final", "Artwork", "Print", ".webp"],
            ),
            (
                "Could not open Client Mockup for Launch.desegnos: invalid format",
                &["Client", "Mockup", "Launch"],
            ),
        ];
        for (input, forbidden) in cases {
            let scrubbed = scrub_message(input);
            for word in forbidden {
                assert!(
                    !scrubbed.contains(word),
                    "scrubbed text leaked `{word}` from `{input}` -> `{scrubbed}`"
                );
            }
            let report = PendingReport::new(KIND_PANIC, input, "", "");
            let rendered = view(&report);
            for word in forbidden {
                assert!(
                    !rendered.summary.contains(word) && !rendered.body.contains(word),
                    "crash report leaked `{word}` from `{input}` -> `{}` / `{}`",
                    rendered.summary,
                    rendered.body
                );
            }
        }
        assert_eq!(
            scrub_message("Could not import /tmp/Designs for Print/Final Artwork.webp: missing"),
            "Could not import <path>: missing"
        );
        assert_eq!(
            scrub_message("Import failed at weird/Folder Name/Asset.webp because reason"),
            "Import failed at <path> because reason"
        );
        assert_eq!(
            scrub_message(r"Import failed at subdir\Folder Name because reason"),
            "<redacted>"
        );
    }

    #[test]
    fn crash_report_bodies_scrub_or_omit_relative_and_absolute_stack_frames() {
        let stack = [
            "TypeError: Cannot read properties of undefined",
            "    at updateLayout (assets/Canvas Preview/editor.js:31:7)",
            "    at dispatch (file:///Users/alice/Canvas%20Preview/main.mjs:102:15)",
            "    at onClick (/home/alice/Projects/My App/ui/app.ts:44:2)",
            r"    at handler (C:\Users\Alice Smith\AppData\Local\Desegnos\app.js:12:3)",
            "    at localHelper (editor.js:31:7)",
            "    at updateLayout@assets/Canvas Preview/editor.js:31:7",
            "    at httpsHandler (https://127.0.0.1:4123/assets/Canvas%20Preview/host.js:9:1)",
            "   0: desegnos_desktop::ui::update",
            "             at /home/alice/.cargo/registry/src/foo.rs:12:5",
            "             at crates/desegnos-core/src/elements.rs:99:1",
            "    at unparsed\\Folder Name",
            "    frame: Mystery\\Dir Name",
        ]
        .join("\n");
        let report = PendingReport::new(
            KIND_FRONTEND,
            "Editor failed in assets/Canvas Preview/editor.js:31:7",
            "assets/Canvas Preview/editor.js:31:7",
            &stack,
        );
        let rendered = view(&report);
        for field in [&rendered.summary, &rendered.body, &report.backtrace, &report.location] {
            for forbidden in [
                "assets",
                "Canvas",
                "Preview",
                "editor.js",
                "main.mjs",
                "app.ts",
                "app.js",
                "host.js",
                "foo.rs",
                "elements.rs",
                "Alice",
                "Smith",
                "unparsed",
                "Folder",
                "Mystery",
                "Dir",
                "Desegnos\\app",
                "file://",
            ] {
                assert!(
                    !field.contains(forbidden),
                    "field leaked `{forbidden}`:\n{field}"
                );
            }
        }
        assert!(rendered.body.contains("    at updateLayout (<path>)"), "{}", rendered.body);
        assert!(rendered.body.contains("    at dispatch (<path>)"), "{}", rendered.body);
        assert!(rendered.body.contains("    at onClick (<path>)"), "{}", rendered.body);
        assert!(rendered.body.contains("    at handler (<path>)"), "{}", rendered.body);
        assert!(rendered.body.contains("    at localHelper (<file>)"), "{}", rendered.body);
        assert!(rendered.body.contains("    at updateLayout@<path>"), "{}", rendered.body);
        assert!(rendered.body.contains("    at httpsHandler (https://127.0.0.1:4123)"), "{}", rendered.body);
        assert!(rendered.body.contains("   0: desegnos_desktop::ui::update"), "{}", rendered.body);
        assert!(rendered.body.contains("             at <path>"), "{}", rendered.body);
        assert!(!rendered.body.contains("crates/"), "{}", rendered.body);
        assert!(!rendered.body.contains("frame:"), "{}", rendered.body);
    }

    #[test]
    fn secrets_are_removed() {
        let long = "a".repeat(64);
        let text = format!(
            "sk-abcdefghijklmnop ghp_abcdefghijklmnop AIzaabcdefghijklmnop Bearer abcdefghijklmnop eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjM0In0.signature key=secretvalue {long}"
        );
        let scrubbed = scrub_with(&text, None, None);
        assert!(!scrubbed.contains("sk-abc"), "{scrubbed}");
        assert!(!scrubbed.contains("ghp_"), "{scrubbed}");
        assert!(!scrubbed.contains("AIza"), "{scrubbed}");
        assert!(!scrubbed.contains("abcdefghijklmnop"), "{scrubbed}");
        assert!(!scrubbed.contains("eyJ"), "{scrubbed}");
        assert!(!scrubbed.contains("secretvalue"), "{scrubbed}");
        assert!(!scrubbed.contains(&long), "{scrubbed}");
        assert!(scrubbed.contains("<key>"), "{scrubbed}");
        assert!(scrubbed.contains("<token>"), "{scrubbed}");
        assert!(scrubbed.contains("<redacted>"), "{scrubbed}");
    }

    #[test]
    fn emails_and_url_queries_are_removed() {
        let text = "Mail alice@example.com or https://example.com/path?key=secret&token=abc#frag";
        let scrubbed = scrub_with(text, None, None);
        assert!(scrubbed.contains("<email>"), "{scrubbed}");
        assert!(scrubbed.contains("https://example.com"), "{scrubbed}");
        assert!(!scrubbed.contains("alice@"), "{scrubbed}");
        assert!(!scrubbed.contains("secret"), "{scrubbed}");
        assert!(!scrubbed.contains("token=abc"), "{scrubbed}");
        assert!(!scrubbed.contains("/path"), "{scrubbed}");
    }

    #[test]
    fn a_big_report_still_fits_in_the_issue_address() {
        let report = PendingReport::new(
            KIND_PANIC,
            "It broke",
            "src/main.rs:1:2",
            &"frame with some detail\n".repeat(4000),
        );
        let url = issue_url(&report);
        assert!(url.len() <= MAX_URL_BYTES, "{} bytes", url.len());
        assert!(
            url.starts_with(&format!("{REPOSITORY}/issues/new?")),
            "{url}"
        );
        assert!(url.contains("labels=crash"), "{url}");
        assert!(url.contains("truncated"), "{url}");
    }

    #[test]
    fn a_normal_report_keeps_its_whole_body() {
        let url = issue_url(&sample());
        assert!(url.len() <= MAX_URL_BYTES);
        assert!(!url.contains("truncated"));
    }

    #[test]
    fn a_dead_instance_leaves_an_unexpected_exit_report() {
        let temp = Temp::new();
        write_marker(&temp.0).unwrap();
        fs::write(
            report_directory(&temp.0).join(RUNNING_FILE),
            br#"{"pid":999999,"started_at":"before"}"#,
        )
        .unwrap();
        begin_session_with(&temp.0, |_| false).unwrap();
        let report = read_report(&temp.0).expect("an unexpected exit is recorded");
        assert_eq!(report.kind, KIND_UNEXPECTED);
        assert!(report.backtrace.is_empty());
        let marker = read_marker(&report_directory(&temp.0).join(RUNNING_FILE)).unwrap();
        assert_eq!(marker.pid, std::process::id());
    }

    #[test]
    fn a_live_other_instance_does_not_create_a_report() {
        let temp = Temp::new();
        install_start(&temp.0).unwrap();
        fs::write(
            report_directory(&temp.0).join(RUNNING_FILE),
            br#"{"pid":4242,"started_at":"before"}"#,
        )
        .unwrap();
        begin_session_with(&temp.0, |pid| pid == 4242).unwrap();
        assert!(pending_at(&temp.0).is_none());
        let marker = read_marker(&report_directory(&temp.0).join(RUNNING_FILE)).unwrap();
        assert_eq!(marker.pid, 4242, "the other instance keeps its marker");
    }

    #[test]
    fn an_existing_report_is_not_replaced_by_an_unexpected_exit() {
        let temp = Temp::new();
        record_frontend_at(&temp.0, "Editor failed", "stack").unwrap();
        fs::write(
            report_directory(&temp.0).join(RUNNING_FILE),
            br#"{"pid":999999,"started_at":"before"}"#,
        )
        .unwrap();
        begin_session_with(&temp.0, |_| false).unwrap();
        let report = read_report(&temp.0).unwrap();
        assert_eq!(report.kind, KIND_FRONTEND);
        assert_eq!(report.message, "Editor failed");
    }

    #[test]
    fn the_panic_writer_records_a_report() {
        let temp = Temp::new();
        record_panic_at(&temp.0, "boom", "src/lib.rs:10:4", "0: frame");
        let report = read_report(&temp.0).unwrap();
        assert_eq!(report.kind, KIND_PANIC);
        assert_eq!(report.version, env!("CARGO_PKG_VERSION"));
        assert_eq!(report.message, "boom");
        assert_eq!(report.location, "src/lib.rs:10:4");
        assert_eq!(report.backtrace, "0: frame");
        assert!(report.os == std::env::consts::OS);
        assert!(!report.time.is_empty());
    }

    #[test]
    fn dismissing_removes_only_the_pending_report() {
        let temp = Temp::new();
        record_frontend_at(&temp.0, "Editor failed", "stack").unwrap();
        assert!(pending_at(&temp.0).is_some());
        dismiss_at(&temp.0).unwrap();
        assert!(pending_at(&temp.0).is_none());
        dismiss_at(&temp.0).unwrap();
    }

    fn record_panic_at(folder: &Path, message: &str, location: &str, backtrace: &str) {
        let report = PendingReport::new(KIND_PANIC, message, location, backtrace);
        write_pending(folder, &report).unwrap();
    }
}
