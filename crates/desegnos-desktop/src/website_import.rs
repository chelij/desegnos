use crate::local_site::{LocalSite, decode_path as decode_site_path};
use crate::native_files::{LockExt, NativeResult, message};
use crate::workspace::WorkspaceState;
use desegnos_ai::WebUrl as Url;
use desegnos_core::WebCapture;
use desegnos_storage::{WebsiteSnapshot, new_import_folder, write_website_snapshot};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
    sync::Mutex,
};
use crate::host::{AppHandle, State};
use uuid::Uuid;

type ImportState<'a> = State<'a, Mutex<WebsiteImportState>>;

use desegnos_core::limits::{
    DEFAULT_PICTURE_WIDTH, MAX_IMPORT_CAPTURES, MAX_IMPORT_PAGES, MAX_IMPORTED_PICTURE_TOTAL,
    MAX_IMPORTED_PICTURES, MAX_WEBSITE_BYTES, MAX_WEBSITE_FILE_BYTES,
};

struct ImportSource {
    folder: PathBuf,
    base_url: String,
    pages: Vec<ImportPage>,
}

struct ImportPage {
    file: String,
    route: String,
    title: String,
}

#[derive(Default)]
pub struct WebsiteImportState {
    revision: u64,
    site: LocalSite,
    source: Option<ImportSource>,
}

impl Drop for WebsiteImportState {
    fn drop(&mut self) {
        self.clear();
    }
}

impl WebsiteImportState {
    fn clear(&mut self) {
        self.revision = self.revision.wrapping_add(1);
        self.site.stop();
        if let Some(source) = self.source.take() {
            let _ = fs::remove_dir_all(source.folder);
        }
    }
}

pub const DEFAULT_WEBSITE_EXTRACTOR: &str =
    include_str!("../../desegnos-ui/assets/website-extractor.js");

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WebsiteImportPageView {
    pub(crate) route: String,
    pub(crate) title: String,
    pub(crate) url: String,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WebsiteImportView {
    pub(crate) id: Uuid,
    pub(crate) name: String,
    pub(crate) base_url: String,
    pub(crate) extractor_url: String,
    pub(crate) pages: Vec<WebsiteImportPageView>,
    pub(crate) total_pages: usize,
    pub(crate) identity_source: Option<crate::identity::IdentitySourceManifest>,
    pub(crate) identity_error: Option<String>,
    pub(crate) skipped: Vec<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WebsiteImportResultView {
    workspace: crate::workspace::WorkspaceView,
    pages: usize,
    layers: usize,
    pictures: usize,
    warnings: Vec<String>,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum WebsiteSourceKind {
    Folder,
    Zip,
    File,
}

fn extractor_html(script: &str) -> String {
    format!(
        "<!doctype html><html><head><meta charset=\"utf-8\"><title>Importing page</title>\
<style>html,body{{margin:0;padding:0;background:#fff}}#stage{{display:block}}</style></head>\
<body><div id=\"stage\"></div><script>{script}</script></body></html>"
    )
}

fn import_host_html() -> &'static str {
    r#"<!doctype html><meta charset="utf-8"><style>body{margin:0}iframe{border:0}</style><script>
window.startImport = async function(config) {
  const post = (event, payload = {}) => window.ipc.postMessage(JSON.stringify({event, token: config.token, ...payload}));
  async function capture(page, width) {
    return new Promise((resolve, reject) => {
      const id = Array.from(crypto.getRandomValues(new Uint8Array(16)), b => b.toString(16).padStart(2, '0')).join('');
      const frame = document.createElement('iframe');
      frame.width = width;
      frame.height = width >= 700 ? 900 : 844;
      frame.sandbox = 'allow-scripts allow-same-origin';
      const timer = setTimeout(() => done('That page took too long to render.'), 32000);
      function done(error, value) {
        clearTimeout(timer);
        removeEventListener('message', message);
        frame.remove();
        error ? reject(Error(error)) : resolve(value);
      }
      function message(e) {
        if (e.source !== frame.contentWindow || e.origin !== new URL(config.source.extractorUrl).origin || e.data?.id !== id) return;
        if (e.data.type === 'desegnos-extract') {
          const c = e.data.capture;
          c.site = config.source.name;
          c.route = page.route;
          c.scripts = c.scripts.map(s => ({...s, src: s.src?.startsWith(config.source.baseUrl) ? s.src.slice(config.source.baseUrl.length) : s.src}));
          done(null, c);
        } else if (e.data.type === 'desegnos-extract-error') {
          done(e.data.message);
        }
      }
      addEventListener('message', message);
      frame.src = config.source.extractorUrl + '?id=' + encodeURIComponent(id) + '&url=' + encodeURIComponent(page.url) + '&width=' + width;
      document.body.append(frame);
    });
  }
  const captures = [], warnings = [];
  for (let i = 0; i < config.pages.length; i++) {
    const page = config.pages[i];
    post('import-progress', {message: 'Rendering ' + (page.title || page.route) + ' (' + (i + 1) + '/' + config.pages.length + ')'});
    for (const width of [1440, 390]) {
      try {
        captures.push(await capture(page, width));
      } catch (error) {
        warnings.push(page.route + ': ' + error.message);
      }
    }
  }
  post('import-captured', {captures, warnings});
};
addEventListener('DOMContentLoaded', () => {
  window.ipc.postMessage(JSON.stringify({event: 'import-host-ready'}));
});
</script>"#
}

fn page_url(base_url: &str, file: &str) -> String {
    let mut url = Url::parse(base_url).expect("local server URL");
    url.path_segments_mut()
        .expect("local server path")
        .pop_if_empty()
        .extend(file.split('/'));
    url.to_string()
}

fn begin_read(state: &Mutex<WebsiteImportState>) -> NativeResult<u64> {
    let mut state = state.locked();
    state.revision = state.revision.wrapping_add(1);
    Ok(state.revision)
}

fn install(
    state: &Mutex<WebsiteImportState>,
    revision: u64,
    snapshot: WebsiteSnapshot,
    identity: &Mutex<crate::identity::IdentityService>,
    project: Option<desegnos_storage::IdentitySource>,
    extractor: &str,
) -> NativeResult<WebsiteImportView> {
    let mut state = state.locked();
    if state.revision != revision {
        return Err("The import was stopped.".into());
    }
    let (identity_source, identity_error) =
        match identity.locked().retain_import_snapshot(&snapshot, project) {
            Ok(source) => (Some(source), None),
            Err(reason) => (None, Some(reason)),
        };
    let folder = new_import_folder().map_err(message)?;
    write_website_snapshot(&folder, &snapshot).map_err(message)?;
    fs::write(
        folder.join("__desegnos_extract.html"),
        extractor_html(extractor),
    )
    .map_err(message)?;
    fs::write(folder.join("__desegnos_import.html"), import_host_html()).map_err(message)?;
    let name = snapshot.name.clone();
    let mut seen_routes = BTreeSet::new();
    let mut pages = snapshot
        .pages
        .iter()
        .filter(|page| {
            let key = page.route.trim_end_matches('/').to_ascii_lowercase();
            seen_routes.insert(if key.is_empty() { "/".into() } else { key })
        })
        .map(|page| ImportPage {
            file: page.file.clone(),
            route: page.route.clone(),
            title: page.title.clone(),
        })
        .collect::<Vec<_>>();
    let total_pages = pages.len();
    pages.truncate(MAX_IMPORT_PAGES);
    state.clear();
    let base_url = state
        .site
        .serve(&folder, MAX_WEBSITE_BYTES)
        .map_err(message)?;
    let id = Uuid::new_v4();
    let view = WebsiteImportView {
        id,
        name: name.clone(),
        total_pages,
        identity_source,
        identity_error,
        skipped: snapshot.skipped.clone(),
        base_url: base_url.clone(),
        extractor_url: format!("{base_url}__desegnos_extract.html"),
        pages: pages
            .iter()
            .map(|page| WebsiteImportPageView {
                route: page.route.clone(),
                title: page.title.clone(),
                url: page_url(&base_url, &page.file),
            })
            .collect(),
    };
    state.source = Some(ImportSource {
        folder,
        base_url,
        pages,
    });
    Ok(view)
}

pub async fn prepare_website_import_url(
    state: ImportState<'_>,
    identity: State<'_, Mutex<crate::identity::IdentityService>>,
    url: String,
    extractor: String,
) -> Result<WebsiteImportView, crate::native_error::NativeFailure> {
    crate::native_error::NativeErrorKind::Command
        .run_async(async {
            let revision = begin_read(&state)?;
            let fetcher = crate::testing::website_fetcher()?;
            let snapshot = fetcher.fetch_website_snapshot(&url).await?;
            let script = if extractor.trim().is_empty() {
                DEFAULT_WEBSITE_EXTRACTOR
            } else {
                extractor.as_str()
            };
            install(&state, revision, snapshot, &identity, None, script)
        })
        .await
}

pub async fn prepare_website_import_local(
    state: ImportState<'_>,
    identity: State<'_, Mutex<crate::identity::IdentityService>>,
    paths: Vec<PathBuf>,
    extractor: String,
) -> Result<WebsiteImportView, crate::native_error::NativeFailure> {
    crate::native_error::NativeErrorKind::Command
        .run_async(async {
            if paths.is_empty() {
                return Err("Provide at least one local HTML file, folder, or ZIP path.".into());
            }
            let revision = begin_read(&state)?;
            let (snapshot, project) = crate::host::async_runtime::spawn_blocking(move || {
                for path in &paths {
                    if !path.exists() {
                        return Err(format!(
                            "Website import path does not exist: {}",
                            path.display()
                        ));
                    }
                }
                if paths.len() == 1
                    && paths[0]
                        .extension()
                        .is_some_and(|ext| ext.eq_ignore_ascii_case("desegnos"))
                {
                    let source =
                        desegnos_storage::collect_identity_source(&paths[0]).map_err(message)?;
                    let snapshot = WebsiteSnapshot {
                        name: source.name.clone(),
                        ..Default::default()
                    };
                    return Ok::<_, String>((snapshot, Some(source)));
                }
                let snapshot = if paths.len() == 1
                    && (paths[0].is_dir()
                        || paths[0]
                            .extension()
                            .is_some_and(|ext| ext.eq_ignore_ascii_case("zip")))
                {
                    desegnos_storage::website_snapshot::collect_import_snapshot(&paths[0])
                } else {
                    desegnos_storage::website_snapshot::collect_import_html(&paths)
                }
                .map_err(message)?;
                Ok::<_, String>((snapshot, None))
            })
            .await
            .map_err(message)??;
            let script = if extractor.trim().is_empty() {
                DEFAULT_WEBSITE_EXTRACTOR
            } else {
                extractor.as_str()
            };
            install(&state, revision, snapshot, &identity, project, script)
        })
        .await
}

pub async fn pick_website_import_source(
    app: AppHandle,
    state: ImportState<'_>,
    identity: State<'_, Mutex<crate::identity::IdentityService>>,
    kind: WebsiteSourceKind,
    extractor: String,
) -> Result<Option<WebsiteImportView>, crate::native_error::NativeFailure> {
    crate::native_error::NativeErrorKind::Command
        .run_async(async {
            let revision = begin_read(&state)?;
            let picked = crate::host::async_runtime::spawn_blocking(move || {
                let dialog = app.dialog().file();
                let picked = crate::file_dialogs::picked(match kind {
                    WebsiteSourceKind::Folder => {
                        dialog.blocking_pick_folder().map(|path| vec![path])
                    }
                    WebsiteSourceKind::File => dialog
                        .add_filter("HTML files", &["html", "htm"])
                        .add_filter("Desegnos project", &["desegnos"])
                        .blocking_pick_files(),
                    WebsiteSourceKind::Zip => dialog
                        .add_filter("Website ZIP", &["zip"])
                        .blocking_pick_file()
                        .map(|path| vec![path]),
                })?;
                let Some(picked) = picked else {
                    return Ok(None);
                };
                let paths = picked
                    .into_iter()
                    .map(|path| path.into_path().map_err(message))
                    .collect::<NativeResult<Vec<_>>>()?;
                if matches!(kind, WebsiteSourceKind::File)
                    && paths.len() == 1
                    && paths[0]
                        .extension()
                        .is_some_and(|ext| ext.eq_ignore_ascii_case("desegnos"))
                {
                    let source =
                        desegnos_storage::collect_identity_source(&paths[0]).map_err(message)?;
                    let snapshot = WebsiteSnapshot {
                        name: source.name.clone(),
                        ..Default::default()
                    };
                    return Ok(Some((snapshot, Some(source))));
                }
                let snapshot = if matches!(kind, WebsiteSourceKind::File) {
                    desegnos_storage::website_snapshot::collect_import_html(&paths)
                } else {
                    desegnos_storage::website_snapshot::collect_import_snapshot(
                        paths.first().ok_or("Choose a website folder or ZIP.")?,
                    )
                }
                .map_err(message)?;
                Ok::<_, String>(Some((snapshot, None)))
            })
            .await
            .map_err(message)??;
            picked
                .map(|(snapshot, project)| {
                    install(&state, revision, snapshot, &identity, project, &extractor)
                })
                .transpose()
        })
        .await
}

pub fn cancel_website_import(
    state: ImportState<'_>,
) -> Result<(), crate::native_error::NativeFailure> {
    crate::native_error::NativeErrorKind::Command.run(|| -> NativeResult<()> {
        state.locked().clear();
        Ok(())
    })
}

fn image_mime(name: &str) -> Option<&'static str> {
    match name.rsplit('.').next()?.to_ascii_lowercase().as_str() {
        "png" => Some("image/png"),
        "jpg" | "jpeg" => Some("image/jpeg"),
        "webp" => Some("image/webp"),
        "gif" => Some("image/gif"),
        "svg" => Some("image/svg+xml"),
        "avif" => Some("image/avif"),
        _ => None,
    }
}

fn decode_path(path: &str) -> Option<String> {
    decode_site_path(path)
        .filter(|value| !value.is_empty() && value.split('/').all(|part| !part.is_empty()))
}

fn same_origin_as_base(source: &str, base_url: &str) -> bool {
    let (Ok(url), Ok(base)) = (Url::parse(source), Url::parse(base_url)) else {
        return false;
    };
    url.scheme() == base.scheme()
        && url.host_str() == base.host_str()
        && url.port_or_known_default() == base.port_or_known_default()
}

fn local_image(folder: &Path, base_url: &str, source: &str) -> Option<Vec<u8>> {
    if !same_origin_as_base(source, base_url) {
        return None;
    }
    let url = Url::parse(source).ok()?;
    let base = Url::parse(base_url).ok()?;
    let rest = url
        .path()
        .strip_prefix(base.path())
        .unwrap_or_else(|| url.path())
        .trim_start_matches('/');
    let path = decode_path(rest)?;
    let mut file = folder.to_path_buf();
    for part in path.split('/') {
        file.push(part);
    }
    let canonical_folder = folder.canonicalize().ok()?;
    let canonical = file.canonicalize().ok()?;
    if !canonical.starts_with(&canonical_folder) {
        return None;
    }
    let metadata = fs::metadata(&canonical).ok()?;
    if !metadata.is_file() || metadata.len() > MAX_WEBSITE_FILE_BYTES as u64 {
        return None;
    }
    fs::read(canonical).ok()
}

fn element_count(elements: &[desegnos_core::Element]) -> usize {
    elements.iter().map(|element| 1 + element_count(&element.children)).sum()
}

pub async fn import_website_pages(
    state: ImportState<'_>,
    workspace: WorkspaceState<'_>,
    captures: Vec<WebCapture>,
) -> Result<WebsiteImportResultView, crate::native_error::NativeFailure> {
    crate::native_error::NativeErrorKind::Command
        .run_async(async {
    if captures.is_empty() {
        return Err("Render at least one page before importing it.".into());
    }
    if captures.len() > MAX_IMPORT_CAPTURES {
        return Err(format!(
            "A website import renders at most {MAX_IMPORT_PAGES} pages at two widths."
        ));
    }
    let (folder, base_url, pages) = {
        let state = state.locked();
        let source = state
            .source
            .as_ref()
            .ok_or("Read a website or choose a folder before importing.")?;
        (
            source.folder.clone(),
            source.base_url.clone(),
            source
                .pages
                .iter()
                .map(|page| (page_url(&source.base_url, &page.file), page.route.clone()))
                .collect::<BTreeMap<_, _>>(),
        )
    };
    for capture in &captures {
        if pages.get(&capture.url) != Some(&capture.route) {
            return Err("A captured page is not part of the website being imported.".into());
        }
    }
    let sources = desegnos_core::web_capture_image_sources(&captures);
    if sources.len() > MAX_IMPORTED_PICTURES {
        return Err(format!(
            "This import uses {} pictures; the limit is {MAX_IMPORTED_PICTURES}. Choose a smaller site.",
            sources.len()
        ));
    }
    let fetcher = crate::testing::website_fetcher()?;
    let mut picture_ids = BTreeMap::new();
    let mut pictures = BTreeMap::new();
    let mut total = 0usize;
    let mut warnings = Vec::new();
    for source in sources {
        let resolved = if source.to_ascii_lowercase().starts_with("data:image/") {
            match desegnos_core::limits::decode_imported_image_data_uri(&source) {
                Ok((mime, bytes)) => Some((mime.to_owned(), bytes)),
                Err(reason) => {
                    warnings.push(format!(
                        "An embedded image could not be imported: {}",
                        reason.0
                    ));
                    None
                }
            }
        } else if source.starts_with(&base_url) || same_origin_as_base(&source, &base_url) {
            let path = Url::parse(&source)
                .map(|url| url.path().to_owned())
                .unwrap_or_else(|_| source.clone());
            match local_image(&folder, &base_url, &source)
                .and_then(|bytes| image_mime(&path).map(|mime| (mime.to_owned(), bytes)))
            {
                Some(pair) => Some(pair),
                None => {
                    warnings.push(format!("A picture could not be loaded: {path}"));
                    None
                }
            }
        } else {
            match fetcher.fetch_website_image(&source).await {
                Ok((bytes, mime)) => Some((mime, bytes)),
                Err(reason) => {
                    warnings.push(reason);
                    None
                }
            }
        };
        let Some((mut mime, mut bytes)) = resolved else {
            continue;
        };
        if bytes.is_empty() || bytes.len() > MAX_WEBSITE_FILE_BYTES {
            warnings.push(format!(
                "A picture over {} MiB was left out: {source}",
                MAX_WEBSITE_FILE_BYTES / 1024 / 1024
            ));
            continue;
        }
        if mime.eq_ignore_ascii_case("image/avif") {
            let avif_bytes = bytes;
            match crate::host::async_runtime::spawn_blocking(move || {
                crate::canvas_capture::decode_avif_to_png_cef(&avif_bytes)
            })
            .await
            {
                Ok(Ok(png)) => {
                    mime = "image/png".into();
                    bytes = png;
                }
                Ok(Err(reason)) => {
                    warnings.push(format!("An AVIF image could not be imported: {reason}"));
                    continue;
                }
                Err(reason) => {
                    warnings.push(format!("An AVIF image could not be imported: {reason}"));
                    continue;
                }
            }
        }
        total = total.saturating_add(bytes.len());
        if total > MAX_IMPORTED_PICTURE_TOTAL {
            warnings.push("Picture downloads reached the import size limit.".into());
            break;
        }
        let (picture, stored) =
            desegnos_core::Project::prepare_picture_bytes(&mime, &bytes, DEFAULT_PICTURE_WIDTH)
                .map_err(message)?;
        picture_ids.insert(source, picture);
        pictures.insert(picture, stored);
    }
    let project = workspace
        .locked()
        .project()
        .map_err(message)?
        .clone();
    let (imported, artwork) =
        desegnos_core::import_website_document(&captures, &picture_ids, &project).map_err(message)?;
    let page_count = imported.pages.len();
    let layers = artwork.values().map(|elements| element_count(elements)).sum::<usize>();
    warnings.extend(imported.warnings.iter().cloned());
    let picture_count = pictures.len();
    let view = workspace
        .locked()
        .import_website(imported, artwork, pictures)?;
    state.locked().clear();
    Ok(WebsiteImportResultView {
        workspace: view,
        pages: page_count,
        layers,
        pictures: picture_count,
        warnings,
    })

    })
        .await
}

include!(concat!(env!("OUT_DIR"), "/gpui_rpc_website_import.rs"));

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn des347_local_site_root_relative_referer_and_same_origin_local_image() {
        use std::io::{Read, Write};
        let folder =
            std::env::temp_dir().join(format!("desegnos-des347-site-{}", Uuid::new_v4()));
        std::fs::create_dir_all(folder.join("assets")).unwrap();
        let png_bytes = b"\x89PNG\r\n\x1a\nfake-png";
        std::fs::write(folder.join("assets").join("photo.png"), png_bytes).unwrap();
        std::fs::write(folder.join("index.html"), b"<img src=\"/assets/photo.png\">").unwrap();

        let mut site = LocalSite::default();
        let base_url = site.serve(&folder, 1024 * 1024).unwrap();
        let rest = base_url
            .strip_prefix("http://127.0.0.1:")
            .and_then(|rest| rest.split_once('/'))
            .unwrap();
        let port: u16 = rest.0.parse().unwrap();
        let token = rest.1.trim_end_matches('/');

        let fetch = |req: &str| -> String {
            let mut stream =
                std::net::TcpStream::connect((std::net::Ipv4Addr::LOCALHOST, port)).unwrap();
            stream
                .set_read_timeout(Some(std::time::Duration::from_secs(5)))
                .unwrap();
            write!(stream, "{req}").unwrap();
            let mut buf = Vec::new();
            stream.read_to_end(&mut buf).unwrap();
            String::from_utf8_lossy(&buf).into_owned()
        };

        let unauth = fetch(&format!(
            "GET /assets/photo.png HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n"
        ));
        assert!(unauth.starts_with("HTTP/1.1 404"), "unauthenticated root-relative must 404: {unauth}");

        let ok = fetch(&format!(
            "GET /assets/photo.png HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nReferer: http://127.0.0.1:{port}/{token}/index.html\r\nConnection: close\r\n\r\n"
        ));
        assert!(ok.starts_with("HTTP/1.1 200"), "tokenized Referer root-relative must 200: {ok}");
        assert!(ok.contains("fake-png"));

        let trav = fetch(&format!(
            "GET /../secret.txt HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nReferer: http://127.0.0.1:{port}/{token}/index.html\r\nConnection: close\r\n\r\n"
        ));
        assert!(trav.starts_with("HTTP/1.1 404"), "traversal must 404: {trav}");

        let root_rel_url = format!("http://127.0.0.1:{port}/assets/photo.png");
        let tok_url = format!("http://127.0.0.1:{port}/{token}/assets/photo.png");
        assert!(same_origin_as_base(&root_rel_url, &base_url));
        assert_eq!(local_image(&folder, &base_url, &root_rel_url).as_deref(), Some(png_bytes.as_slice()));
        assert_eq!(local_image(&folder, &base_url, &tok_url).as_deref(), Some(png_bytes.as_slice()));
        assert_eq!(local_image(&folder, &base_url, "https://example.com/assets/photo.png"), None);

        site.stop();
        let _ = std::fs::remove_dir_all(&folder);
    }

    #[test]
    fn des347_import_website_pages_decodes_case_insensitive_png_and_percent_svg_and_warns_on_invalid() {
        use crate::host::Manager;
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(async {
            let folder = std::env::temp_dir().join(format!("desegnos-des347-imp-{}", Uuid::new_v4()));
            std::fs::create_dir_all(&folder).unwrap();
            let app = crate::host::AppHandle::new();
            let ws = crate::workspace::Workspace::initialize(&app, folder.clone()).unwrap();
            app.manage(Mutex::new(ws));
            crate::workspace::new_untitled_project(
                app.state::<Mutex<crate::workspace::Workspace>>(),
                Some(desegnos_core::Appearance::Light),
                Some(desegnos_core::CanvasTemplate::Blank),
            )
            .unwrap_or_else(|e| panic!("new_untitled_project failed: {}", e.message));

            let (captures, route, page_url_str) = if let Ok(cap_path) = std::env::var("DESEGNOS_ORACLE_CAPTURE_JSON") {
                let raw = std::fs::read_to_string(&cap_path).unwrap();
                let cap: WebCapture = serde_json::from_str(&raw).unwrap();
                let r = cap.route.clone();
                let u = cap.url.clone();
                (vec![cap], r, u)
            } else {
                let upper_png = "DATA:IMAGE/PNG;BASE64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg";
                let pct_svg = "data:image/svg+xml,%3Csvg%20xmlns%3D%22http%3A%2F%2Fwww.w3.org%2F2000%2Fsvg%22%20width%3D%2216%22%20height%3D%2216%22%3E%3Crect%20width%3D%2216%22%20height%3D%2216%22%20fill%3D%22%23ff6600%22%2F%3E%3C%2Fsvg%3E";
                let bad_uri = "data:image/png;base64,!!!";
                let u = "http://127.0.0.1:4321/index.html".to_owned();
                let cap = WebCapture {
                    url: u.clone(),
                    site: "site".into(),
                    route: "/".into(),
                    title: "DataUriImport".into(),
                    width: 640.0,
                    height: 400.0,
                    nodes: vec![desegnos_core::WebNode {
                        tag: "body".into(),
                        rect: desegnos_core::Rect { x: 0.0, y: 0.0, width: 640.0, height: 400.0 },
                        text: None, src: None, poster: None, href: None, input_type: None, placeholder: None, value: None, alt: None,
                        options: vec![], attributes: Default::default(),
                        styles: desegnos_core::WebStyles { background: "rgb(0, 229, 255)".into(), ..Default::default() },
                        children: vec![
                            desegnos_core::WebNode {
                                tag: "div".into(),
                                rect: desegnos_core::Rect { x: 20.0, y: 20.0, width: 120.0, height: 80.0 },
                                text: None, src: None, poster: None, href: None, input_type: None, placeholder: None, value: None, alt: None,
                                options: vec![], attributes: Default::default(),
                                styles: desegnos_core::WebStyles {
                                    background: "#ffffff".into(),
                                    background_image: format!(r#"none, url("{upper_png}")"#),
                                    background_position: "0% 0%, 100% 100%".into(),
                                    background_repeat: "no-repeat, no-repeat".into(),
                                    background_size: "auto, 40px 40px".into(),
                                    ..Default::default()
                                },
                                children: vec![],
                            },
                            desegnos_core::WebNode {
                                tag: "div".into(),
                                rect: desegnos_core::Rect { x: 160.0, y: 20.0, width: 80.0, height: 80.0 },
                                text: None, src: None, poster: None, href: None, input_type: None, placeholder: None, value: None, alt: None,
                                options: vec![], attributes: Default::default(),
                                styles: desegnos_core::WebStyles {
                                    background_image: format!(r#"url("{pct_svg}")"#),
                                    ..Default::default()
                                },
                                children: vec![],
                            },
                            desegnos_core::WebNode {
                                tag: "div".into(),
                                rect: desegnos_core::Rect { x: 260.0, y: 20.0, width: 40.0, height: 40.0 },
                                text: None, src: None, poster: None, href: None, input_type: None, placeholder: None, value: None, alt: None,
                                options: vec![], attributes: Default::default(),
                                styles: desegnos_core::WebStyles {
                                    background_image: format!(r#"url("{bad_uri}")"#),
                                    ..Default::default()
                                },
                                children: vec![],
                            },
                        ],
                    }],
                    scripts: vec![],
                };
                (vec![cap], "/".into(), u)
            };

            let (base_url, file_name) = page_url_str
                .rsplit_once('/')
                .map(|(b, f)| (format!("{b}/"), f.to_owned()))
                .unwrap_or_else(|| ("http://127.0.0.1:4321/".into(), "index.html".into()));
            let mut imp_state = WebsiteImportState::default();
            imp_state.source = Some(ImportSource {
                folder: folder.clone(),
                base_url,
                pages: vec![ImportPage { file: file_name, route, title: "Import".into() }],
            });
            app.manage(Mutex::new(imp_state));

            let result = import_website_pages(
                app.state::<Mutex<WebsiteImportState>>(),
                app.state::<Mutex<crate::workspace::Workspace>>(),
                captures,
            )
            .await
            .unwrap_or_else(|e| panic!("import_website_pages failed: {}", e.message));

            if let Ok(out_dir) = std::env::var("DESEGNOS_ORACLE_OUT_DIR") {
                let out_path = PathBuf::from(out_dir);
                std::fs::create_dir_all(&out_path).unwrap();
                let ws_state = app.state::<Mutex<crate::workspace::Workspace>>();
                let ws_guard = ws_state.locked();
                let project = ws_guard.project().unwrap();
                let imported_page = project.pages.last().expect("imported page");
                let bundle =
                    desegnos_core::direct_export_bundle(project, &[imported_page.id]).unwrap();
                let mut files = Vec::new();
                for (rel, bytes) in &bundle.files {
                    let dst = out_path.join(rel);
                    if let Some(parent) = dst.parent() {
                        std::fs::create_dir_all(parent).unwrap();
                    }
                    std::fs::write(&dst, bytes).unwrap();
                    files.push(rel.clone());
                }
                let desktop_size_id = imported_page.sizes.first().expect("imported layout").id;
                let desktop_suffix = format!("desegnos-layout-{}.html", desktop_size_id.simple());
                let desktop_layout_file = files
                    .iter()
                    .find(|f| f.ends_with(&desktop_suffix))
                    .cloned()
                    .unwrap_or_else(|| desegnos_core::page_file(imported_page));
                let meta = serde_json::json!({
                    "pages": result.pages,
                    "pictures": result.pictures,
                    "warnings": result.warnings,
                    "export_warnings": bundle.warnings,
                    "files": files,
                    "page_file": desegnos_core::page_file(imported_page),
                    "desktop_layout_file": desktop_layout_file,
                    "page_background": imported_page.background,
                });
                std::fs::write(out_path.join("oracle-meta.json"), meta.to_string()).unwrap();
            } else {
                assert_eq!(result.pictures, 2, "must import BOTH uppercase PNG and percent-encoded SVG data URIs");
                assert!(
                    result.warnings.iter().any(|w| w.contains("embedded image could not be imported")),
                    "invalid data URI must emit explicit warning instead of silent drop: {:?}",
                    result.warnings
                );
            }
            let _ = std::fs::remove_dir_all(&folder);
        });
    }
}
