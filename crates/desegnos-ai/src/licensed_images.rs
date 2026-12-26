use crate::{
    CancellationToken,
    public_fetch::{FetchRequest, PublicFetcher},
};
use desegnos_core::{
    LICENSED_IMAGE_LICENSE, LicensedImageCandidate, MAX_LICENSED_IMAGE_CANDIDATES,
    limits::{MAX_DOWNLOADED_IMAGE_BYTES, MAX_WEBSITE_FILE_BYTES},
};
use image::{ImageFormat, ImageReader, Limits};
use reqwest::Url;
use serde::Deserialize;
use std::{collections::BTreeSet, io::Cursor};

const MET_API_ORIGIN: &str = "https://collectionapi.metmuseum.org";
const MET_API_HOST: &str = "collectionapi.metmuseum.org";
const MET_IMAGE_HOST: &str = "images.metmuseum.org";
const MET_OBJECT_PAGE: &str = "https://www.metmuseum.org/art/collection/search";
const MAX_SEARCH_IDS: usize = 20;
const MAX_OBJECT_REQUESTS_PER_QUERY: usize = 6;
const MAX_TOTAL_OBJECT_REQUESTS: usize = 18;
const MAX_METADATA_BYTES: usize = 512 * 1024;
const MAX_CANDIDATE_EDGE: u32 = 1600;

fn catalog_queries(query: &str) -> Vec<String> {
    let words: Vec<String> = query
        .to_ascii_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .filter(|word| {
            !matches!(
                *word,
                "cc0"
                    | "cc"
                    | "public"
                    | "domain"
                    | "creative"
                    | "commons"
                    | "royalty"
                    | "free"
                    | "freecc0"
                    | "image"
                    | "images"
                    | "photo"
                    | "photos"
                    | "photograph"
                    | "picture"
                    | "pictures"
                    | "illustration"
                    | "illustrations"
                    | "graphic"
                    | "graphics"
                    | "background"
                    | "backgrounds"
                    | "texture"
                    | "textures"
                    | "pattern"
                    | "patterns"
                    | "wallpaper"
                    | "banner"
                    | "poster"
                    | "artwork"
                    | "drawing"
                    | "painting"
                    | "mockup"
                    | "thumbnail"
                    | "find"
                    | "search"
                    | "online"
                    | "web"
                    | "replace"
                    | "replacing"
                    | "existing"
                    | "current"
                    | "original"
                    | "licensed"
                    | "license"
                    | "licence"
                    | "use"
                    | "using"
                    | "please"
                    | "make"
                    | "create"
                    | "design"
                    | "generate"
                    | "draw"
                    | "add"
                    | "insert"
                    | "set"
                    | "change"
                    | "the"
                    | "a"
                    | "an"
                    | "of"
                    | "for"
                    | "with"
                    | "and"
                    | "fancy"
            )
        })
        .map(str::to_owned)
        .collect();
    let mut queries = Vec::new();
    let lower = query.to_ascii_lowercase();
    if !words.is_empty() {
        queries.push(words.join(" "));
    }
    if words.len() > 2 {
        let tail = words[words.len() - 2..].join(" ");
        if !queries.contains(&tail) {
            queries.push(tail);
        }
    }
    if lower.contains("background")
        && ((lower.contains("black") && lower.contains("white")) || lower.contains("monochrome"))
        && !queries.iter().any(|query| query == "abstract pattern")
    {
        queries.push("abstract pattern".to_owned());
    }
    queries
}

#[derive(Clone)]
pub struct LicensedImageCatalog {
    api_origin: Url,
    fetcher: PublicFetcher,
    fixture: bool,
}

impl Default for LicensedImageCatalog {
    fn default() -> Self {
        Self::new()
    }
}

impl LicensedImageCatalog {
    pub fn new() -> Self {
        Self {
            api_origin: Url::parse(MET_API_ORIGIN).expect("the fixed Met API origin is valid"),
            fetcher: PublicFetcher::new(),
            fixture: false,
        }
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn for_fixture(origin: &Url) -> Result<Self, String> {
        if origin.scheme() != "http"
            || !origin
                .host_str()
                .is_some_and(|host| matches!(host, "127.0.0.1" | "[::1]"))
        {
            return Err("Test licensed-image sources require a literal loopback HTTP origin.".into());
        }
        Ok(Self {
            api_origin: origin.clone(),
            fetcher: PublicFetcher::for_fixture(origin),
            fixture: true,
        })
    }

    fn listed(&self, url: &Url) -> bool {
        if self.fixture {
            url.origin() == self.api_origin.origin()
        } else {
            url.scheme() == "https"
                && url.port_or_known_default() == Some(443)
                && url.host_str() == Some(MET_API_HOST)
        }
    }

    fn museum_image(&self, url: &Url) -> bool {
        if self.fixture {
            url.origin() == self.api_origin.origin()
        } else {
            url.scheme() == "https"
                && url.port_or_known_default() == Some(443)
                && url.host_str() == Some(MET_IMAGE_HOST)
                && url.username().is_empty()
                && url.password().is_none()
                && url.fragment().is_none()
        }
    }

    fn search_url(&self, query: &str) -> Result<Url, String> {
        let mut url = self
            .api_origin
            .join("/public/collection/v1.1/search")
            .map_err(|_| "The Met catalogue address is unavailable.")?;
        url.query_pairs_mut()
            .append_pair("hasImages", "true")
            .append_pair("limit", "20")
            .append_pair("q", query);
        Ok(url)
    }

    fn object_url(&self, object_id: u64) -> Result<Url, String> {
        self.api_origin
            .join(&format!("/public/collection/v1/objects/{object_id}"))
            .map_err(|_| "The Met object address is unavailable.".to_owned())
    }

    async fn document(
        &self,
        url: &Url,
        mimes: &[&str],
        limit: usize,
        cancellation: &CancellationToken,
    ) -> Result<Vec<u8>, String> {
        let (bytes, _, _) = self
            .fetcher
            .document_with_cancel(
                FetchRequest {
                    url: url.as_str(),
                    mimes,
                    limit,
                    host_lock: url.host_str(),
                },
                cancellation,
            )
            .await
            .map_err(|why| format!("The Met catalogue source {why}."))?;
        Ok(bytes)
    }

    async fn object_ids(
        &self,
        query: &str,
        cancellation: &CancellationToken,
    ) -> Result<Vec<u64>, String> {
        let url = self.search_url(query)?;
        if !self.listed(&url) {
            return Err("The Met catalogue search left its official host.".into());
        }
        let bytes = self
            .document(&url, &["application/json"], MAX_METADATA_BYTES, cancellation)
            .await?;
        let reply: MetSearch = serde_json::from_slice(&bytes)
            .map_err(|_| "The Met catalogue returned an invalid search reply.".to_owned())?;
        Ok(reply
            .object_ids
            .unwrap_or_default()
            .into_iter()
            .filter(|id| *id > 0)
            .take(MAX_SEARCH_IDS)
            .collect())
    }

    async fn object(
        &self,
        object_id: u64,
        cancellation: &CancellationToken,
    ) -> Result<MetObject, String> {
        let url = self.object_url(object_id)?;
        if !self.listed(&url) {
            return Err("The Met object lookup left its official host.".into());
        }
        let bytes = self
            .document(&url, &["application/json"], MAX_METADATA_BYTES, cancellation)
            .await?;
        let object: MetObject = serde_json::from_slice(&bytes)
            .map_err(|_| "The Met catalogue returned an invalid object reply.".to_owned())?;
        if object.object_id != object_id {
            return Err("The Met catalogue returned a different object.".into());
        }
        Ok(object)
    }

    async fn candidate(
        &self,
        object: MetObject,
        cancellation: &CancellationToken,
    ) -> Option<LicensedImageCandidate> {
        if !object.is_public_domain || cancellation.is_cancelled() {
            return None;
        }
        let mut uri = None;
        for address in [&object.primary_image_small, &object.primary_image] {
            if cancellation.is_cancelled() {
                return None;
            }
            let trimmed = address.trim();
            if trimmed.is_empty() {
                continue;
            }
            let Ok(image_url) = Url::parse(trimmed) else { continue; };
            if !self.museum_image(&image_url) { continue; }
            let Ok((bytes, mime, final_url)) = self
                .fetcher
                .document_with_cancel(
                    FetchRequest {
                        url: image_url.as_str(),
                        mimes: &["image/jpeg", "image/png"],
                        limit: MAX_WEBSITE_FILE_BYTES,
                        host_lock: image_url.host_str(),
                    },
                    cancellation,
                )
                .await
            else {
                if cancellation.is_cancelled() {
                    return None;
                }
                continue;
            };
            if cancellation.is_cancelled() {
                return None;
            }
            if self.museum_image(&final_url) {
                uri = normalized_data_uri(&bytes, &mime);
                if uri.is_some() { break; }
            }
        }
        if cancellation.is_cancelled() {
            return None;
        }
        let uri = uri?;
        let (id, stored) = desegnos_core::Project::prepare_picture(&uri, 1440).ok()?;
        let source = object
            .object_url
            .as_deref()
            .and_then(|value| Url::parse(value.trim()).ok())
            .filter(|url| {
                url.scheme() == "https"
                    && url.host_str().is_some_and(|host| {
                        host == "www.metmuseum.org" || host == "metmuseum.org"
                    })
            })
            .map(|url| url.to_string())
            .unwrap_or_else(|| format!("{MET_OBJECT_PAGE}/{}", object.object_id));
        Some(LicensedImageCandidate {
            id,
            title: brief(&object.title, 120, "Met public-domain artwork"),
            creator: brief(&object.artist_display_name, 120, "Unknown maker"),
            license: LICENSED_IMAGE_LICENSE.into(),
            source,
            data_uri: stored,
        })
    }

    pub async fn candidates(
        &self,
        query: &str,
        cancellation: &CancellationToken,
    ) -> Vec<LicensedImageCandidate> {
        if query.trim().is_empty() {
            return Vec::new();
        }
        let queries = catalog_queries(query);
        self.search_terms(&queries, &BTreeSet::new(), cancellation).await
    }

    pub async fn search_terms(
        &self,
        queries: &[String],
        exclude_ids: &BTreeSet<uuid::Uuid>,
        cancellation: &CancellationToken,
    ) -> Vec<LicensedImageCandidate> {
        let mut candidates = Vec::new();
        let mut seen_ids = exclude_ids.clone();
        let mut seen_objects = BTreeSet::new();
        let mut total_requested = 0;
        for catalog_query in queries {
            let trimmed = catalog_query.trim();
            if trimmed.is_empty() {
                continue;
            }
            if cancellation.is_cancelled()
                || candidates.len() >= MAX_LICENSED_IMAGE_CANDIDATES
                || total_requested >= MAX_TOTAL_OBJECT_REQUESTS
            {
                break;
            }
            let Ok(ids) = self.object_ids(trimmed, cancellation).await else {
                if cancellation.is_cancelled() {
                    return Vec::new();
                }
                continue;
            };
            if cancellation.is_cancelled() {
                return Vec::new();
            }
            let remaining_total = MAX_TOTAL_OBJECT_REQUESTS.saturating_sub(total_requested);
            let batch_limit = MAX_OBJECT_REQUESTS_PER_QUERY.min(remaining_total);
            let mut batch = Vec::with_capacity(batch_limit);
            for object_id in ids {
                if batch.len() >= batch_limit {
                    break;
                }
                if seen_objects.insert(object_id) {
                    batch.push(object_id);
                }
            }
            total_requested += batch.len();
            let mut object_tasks = tokio::task::JoinSet::new();
            for (idx, id) in batch.into_iter().enumerate() {
                let catalog = self.clone();
                let cancel = cancellation.clone();
                object_tasks.spawn(async move { (idx, catalog.object(id, &cancel).await) });
            }
            let mut fetched = Vec::new();
            loop {
                tokio::select! {
                    biased;
                    () = cancellation.cancelled() => {
                        object_tasks.abort_all();
                        while object_tasks.join_next().await.is_some() {}
                        return Vec::new();
                    }
                    joined = object_tasks.join_next() => {
                        let Some(joined) = joined else {
                            break;
                        };
                        if let Ok((idx, Ok(obj))) = joined
                            && obj.is_public_domain
                        {
                            fetched.push((idx, obj));
                        }
                    }
                }
            }
            if cancellation.is_cancelled() {
                return Vec::new();
            }
            fetched.sort_by_key(|(idx, _)| *idx);
            let needed = MAX_LICENSED_IMAGE_CANDIDATES.saturating_sub(candidates.len());
            let mut download_tasks = tokio::task::JoinSet::new();
            for (idx, obj) in fetched.into_iter().take(needed) {
                let catalog = self.clone();
                let cancel = cancellation.clone();
                download_tasks.spawn(async move { (idx, catalog.candidate(obj, &cancel).await) });
            }
            let mut downloaded = Vec::new();
            loop {
                tokio::select! {
                    biased;
                    () = cancellation.cancelled() => {
                        download_tasks.abort_all();
                        while download_tasks.join_next().await.is_some() {}
                        return Vec::new();
                    }
                    joined = download_tasks.join_next() => {
                        let Some(joined) = joined else {
                            break;
                        };
                        if let Ok((idx, Some(candidate))) = joined {
                            downloaded.push((idx, candidate));
                        }
                    }
                }
            }
            if cancellation.is_cancelled() {
                return Vec::new();
            }
            downloaded.sort_by_key(|(idx, _)| *idx);
            for (_, candidate) in downloaded {
                if candidates.len() >= MAX_LICENSED_IMAGE_CANDIDATES {
                    break;
                }
                if seen_ids.insert(candidate.id) {
                    candidates.push(candidate);
                }
            }
        }
        candidates
    }
}

#[derive(Deserialize)]
struct MetSearch {
    #[serde(default, rename = "objectIDs")]
    object_ids: Option<Vec<u64>>,
}

#[derive(Deserialize)]
struct MetObject {
    #[serde(rename = "objectID")]
    object_id: u64,
    #[serde(default, rename = "isPublicDomain")]
    is_public_domain: bool,
    #[serde(default, rename = "primaryImage")]
    primary_image: String,
    #[serde(default, rename = "primaryImageSmall")]
    primary_image_small: String,
    #[serde(default)]
    title: String,
    #[serde(default, rename = "artistDisplayName")]
    artist_display_name: String,
    #[serde(default, rename = "objectURL")]
    object_url: Option<String>,
}

fn brief(value: &str, cap: usize, fallback: &str) -> String {
    let value = value
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .filter(|c| !c.is_control())
        .take(cap)
        .collect::<String>();
    if value.is_empty() {
        fallback.into()
    } else {
        value
    }
}

fn normalized_data_uri(bytes: &[u8], mime: &str) -> Option<String> {
    if !matches!(mime, "image/jpeg" | "image/png") {
        return None;
    }
    let expected = if mime == "image/png" {
        ImageFormat::Png
    } else {
        ImageFormat::Jpeg
    };
    if image::guess_format(bytes).ok()? != expected {
        return None;
    }
    let mut reader = ImageReader::new(Cursor::new(bytes)).with_guessed_format().ok()?;
    let mut limits = Limits::default();
    limits.max_image_width = Some(8192);
    limits.max_image_height = Some(8192);
    limits.max_alloc = Some(128 * 1024 * 1024);
    reader.limits(limits);
    let picture = reader.decode().ok()?;
    if picture.width() == 0 || picture.height() == 0 {
        return None;
    }
    let mut edge = MAX_CANDIDATE_EDGE;
    while edge >= 64 {
        let scaled = if picture.width().max(picture.height()) > edge {
            picture.resize(edge, edge, image::imageops::FilterType::Lanczos3)
        } else {
            picture.clone()
        };
        if scaled.color().has_alpha() {
            let mut png = Cursor::new(Vec::new());
            if scaled.write_to(&mut png, ImageFormat::Png).is_ok()
                && png.get_ref().len() <= MAX_DOWNLOADED_IMAGE_BYTES
            {
                return Some(desegnos_core::limits::image_data_uri("image/png", png.get_ref()));
            }
        } else {
            for quality in [85, 75, 65] {
                let mut jpeg = Vec::new();
                if image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, quality)
                    .encode_image(&scaled.to_rgb8())
                    .is_ok()
                    && jpeg.len() <= MAX_DOWNLOADED_IMAGE_BYTES
                {
                    return Some(desegnos_core::limits::image_data_uri("image/jpeg", &jpeg));
                }
            }
        }
        edge = edge * 3 / 4;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    #[test]
    fn catalog_queries_normalize_natural_prompts_without_keyword_blocks() {
        assert_eq!(
            catalog_queries("fancy black and white background image cc0"),
            vec!["black white".to_owned(), "abstract pattern".to_owned()]
        );
        assert!(
            catalog_queries("misty mountain hero photo")
                .iter()
                .any(|query| query == "misty mountain hero")
        );
        assert!(
            catalog_queries("courthouse for legal practice")
                .iter()
                .any(|query| query == "courthouse legal practice")
        );
        assert!(
            catalog_queries("candlelit private dining room")
                .iter()
                .any(|query| query == "candlelit private dining room")
        );
    }

    #[tokio::test]
    async fn fixture_catalogue_requires_public_domain_and_exact_museum_primary_image() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = Url::parse(&format!("http://{}", listener.local_addr().unwrap())).unwrap();
        let mut png = Cursor::new(Vec::new());
        image::DynamicImage::new_rgb8(40, 30)
            .write_to(&mut png, ImageFormat::Png)
            .unwrap();
        let png = png.into_inner();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let captured = seen.clone();
        let server_origin = origin.clone();
        let image_url = origin.join("/images/primary.png").unwrap().to_string();
        let off_host = "https://example.com/not-the-museum.jpg".to_owned();
        let task = tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                let mut bytes = vec![0; 8192];
                let size = socket.read(&mut bytes).await.unwrap();
                let request = String::from_utf8_lossy(&bytes[..size]).to_string();
                let path = request.split_whitespace().nth(1).unwrap_or_default().to_string();
                captured.lock().unwrap().push(path.clone());
                let (mime, body) = if path.starts_with("/public/collection/v1.1/search") {
                    let ids = if path.contains("q=black+white") {
                        "[1,2,3,4]"
                    } else {
                        "[]"
                    };
                    ("application/json", format!(r#"{{"total":4,"objectIDs":{ids}}}"#).into_bytes())
                } else if path == "/public/collection/v1/objects/1" {
                    (
                        "application/json",
                        format!(r#"{{"objectID":1,"isPublicDomain":true,"primaryImage":"{image_url}","title":"Black and white study","artistDisplayName":"A Maker","objectURL":"https://www.metmuseum.org/art/collection/search/1"}}"#).into_bytes(),
                    )
                } else if path == "/public/collection/v1/objects/2" {
                    (
                        "application/json",
                        format!(r#"{{"objectID":2,"isPublicDomain":false,"primaryImage":"{image_url}","title":"Not public domain"}}"#).into_bytes(),
                    )
                } else if path == "/public/collection/v1/objects/3" {
                    (
                        "application/json",
                        format!(r#"{{"objectID":3,"isPublicDomain":true,"primaryImage":"{off_host}","title":"Wrong host"}}"#).into_bytes(),
                    )
                } else if path == "/public/collection/v1/objects/4" {
                    (
                        "application/json",
                        r#"{"objectID":4,"isPublicDomain":true,"primaryImage":"http://127.0.0.1/elsewhere.png","title":"Other origin"}"#.as_bytes().to_vec(),
                    )
                } else if path == "/images/primary.png" {
                    ("image/png", png.clone())
                } else {
                    ("text/plain", b"not found".to_vec())
                };
                let header = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: {mime}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                if socket.write_all(header.as_bytes()).await.is_ok() {
                    let _ = socket.write_all(&body).await;
                }
            }
        });
        let catalog = LicensedImageCatalog::for_fixture(&server_origin).unwrap();
        let candidates = catalog
            .candidates("black white background image cc0", &CancellationToken::new())
            .await;
        assert_eq!(candidates.len(), 1);
        let candidate = &candidates[0];
        assert_eq!(candidate.title, "Black and white study");
        assert_eq!(candidate.creator, "A Maker");
        assert_eq!(candidate.license, LICENSED_IMAGE_LICENSE);
        assert!(candidate.source.starts_with("https://www.metmuseum.org/"));
        assert!(candidate.data_uri.starts_with("data:image/"));
        assert!(desegnos_core::limits::decode_image_data_uri(&candidate.data_uri).is_ok());
        assert!(!seen.lock().unwrap().iter().any(|path| path.contains("elsewhere")));
        let excluded: BTreeSet<uuid::Uuid> = [candidate.id].into_iter().collect();
        let after_exclude = catalog
            .search_terms(&["black white".into()], &excluded, &CancellationToken::new())
            .await;
        assert!(after_exclude.is_empty());
        task.abort();
    }

    #[tokio::test]
    async fn cancelling_during_search_or_metadata_dispatches_zero_subsequent_requests() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = Url::parse(&format!("http://{}", listener.local_addr().unwrap())).unwrap();
        let mut png = Cursor::new(Vec::new());
        image::DynamicImage::new_rgb8(24, 24)
            .write_to(&mut png, ImageFormat::Png)
            .unwrap();
        let png = png.into_inner();
        let seen = Arc::new(Mutex::new(Vec::<String>::new()));
        let captured = seen.clone();
        let (search_arrived_tx, search_arrived_rx) = tokio::sync::oneshot::channel::<()>();
        let (release_search_tx, release_search_rx) = tokio::sync::oneshot::channel::<()>();
        let (meta_arrived_tx, meta_arrived_rx) = tokio::sync::oneshot::channel::<()>();
        let (release_meta_tx, release_meta_rx) = tokio::sync::oneshot::channel::<()>();
        let phase = Arc::new(std::sync::atomic::AtomicUsize::new(1));
        let server_phase = phase.clone();
        let image_url = origin.join("/images/primary.png").unwrap().to_string();

        let search_arrived = Arc::new(Mutex::new(Some(search_arrived_tx)));
        let release_search = Arc::new(Mutex::new(Some(release_search_rx)));
        let meta_arrived = Arc::new(Mutex::new(Some(meta_arrived_tx)));
        let release_meta = Arc::new(Mutex::new(Some(release_meta_rx)));

        let task = tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                let captured = captured.clone();
                let png = png.clone();
                let image_url = image_url.clone();
                let current_phase = server_phase.load(std::sync::atomic::Ordering::SeqCst);
                let search_arrived = search_arrived.clone();
                let release_search = release_search.clone();
                let meta_arrived = meta_arrived.clone();
                let release_meta = release_meta.clone();
                tokio::spawn(async move {
                    let mut bytes = vec![0; 8192];
                    let Ok(size) = socket.read(&mut bytes).await else { return; };
                    if size == 0 {
                        return;
                    }
                    let request = String::from_utf8_lossy(&bytes[..size]).to_string();
                    let path = request.split_whitespace().nth(1).unwrap_or_default().to_string();
                    captured.lock().unwrap().push(format!("p{current_phase}:{path}"));
                    if current_phase == 1 && path.starts_with("/public/collection/v1.1/search") {
                        let tx = search_arrived.lock().unwrap().take();
                        if let Some(tx) = tx {
                            let _ = tx.send(());
                        }
                        let rx = release_search.lock().unwrap().take();
                        if let Some(rx) = rx {
                            let _ = rx.await;
                        }
                    } else if current_phase == 2 && path.starts_with("/public/collection/v1/objects/") {
                        let tx = meta_arrived.lock().unwrap().take();
                        if let Some(tx) = tx {
                            let _ = tx.send(());
                        }
                        let rx = release_meta.lock().unwrap().take();
                        if let Some(rx) = rx {
                            let _ = rx.await;
                        }
                    }
                    let (mime, body) = if path.starts_with("/public/collection/v1.1/search") {
                        (
                            "application/json",
                            b"{\"total\":10,\"objectIDs\":[1,2,3,4,5,6,7,8,9,10]}".to_vec(),
                        )
                    } else if path.starts_with("/public/collection/v1/objects/") {
                        let id: u64 = path
                            .rsplit('/')
                            .next()
                            .and_then(|s| s.parse().ok())
                            .unwrap_or(1);
                        (
                            "application/json",
                            format!(
                                r#"{{"objectID":{id},"isPublicDomain":true,"primaryImage":"{image_url}","title":"Item {id}"}}"#
                            )
                            .into_bytes(),
                        )
                    } else {
                        ("image/png", png)
                    };
                    let header = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: {mime}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    if socket.write_all(header.as_bytes()).await.is_ok() {
                        let _ = socket.write_all(&body).await;
                    }
                });
            }
        });

        // Phase 1: Cancel while the initial /search GET is held in flight -> 0 metadata & 0 image GETs.
        let catalog = LicensedImageCatalog::for_fixture(&origin).unwrap();
        let cancel1 = CancellationToken::new();
        let c1 = cancel1.clone();
        let cat1 = catalog.clone();
        let run1 = tokio::spawn(async move {
            cat1.search_terms(
                &["mountain hero".into(), "fallback term".into()],
                &BTreeSet::new(),
                &c1,
            )
            .await
        });
        search_arrived_rx.await.unwrap();
        cancel1.cancel();
        let out1 = tokio::time::timeout(std::time::Duration::from_secs(1), run1)
            .await
            .expect("cancelled search must return promptly without waiting for held server")
            .unwrap();
        assert!(out1.is_empty());
        let _ = release_search_tx.send(());
        tokio::time::sleep(std::time::Duration::from_millis(80)).await;
        {
            let reqs = seen.lock().unwrap();
            let p1: Vec<_> = reqs.iter().filter(|r| r.starts_with("p1:")).collect();
            assert_eq!(
                p1.len(),
                1,
                "cancelling during initial search must dispatch 0 subsequent metadata or image requests, got {p1:?}"
            );
            assert!(p1[0].contains("/public/collection/v1.1/search"));
        }

        // Phase 2: Cancel while /objects/* metadata GETs are in flight -> 0 /images/* and no second /search GET.
        phase.store(2, std::sync::atomic::Ordering::SeqCst);
        let cancel2 = CancellationToken::new();
        let c2 = cancel2.clone();
        let cat2 = catalog.clone();
        let run2 = tokio::spawn(async move {
            cat2.search_terms(
                &["harbor sunset".into(), "second query".into()],
                &BTreeSet::new(),
                &c2,
            )
            .await
        });
        meta_arrived_rx.await.unwrap();
        cancel2.cancel();
        let out2 = tokio::time::timeout(std::time::Duration::from_secs(1), run2)
            .await
            .expect("cancelled metadata lookup must abort JoinSet promptly")
            .unwrap();
        assert!(out2.is_empty());
        let _ = release_meta_tx.send(());
        tokio::time::sleep(std::time::Duration::from_millis(80)).await;
        {
            let reqs = seen.lock().unwrap();
            let p2: Vec<_> = reqs.iter().filter(|r| r.starts_with("p2:")).collect();
            assert!(
                !p2.iter().any(|r| r.contains("/images/")),
                "cancelling during metadata lookup must dispatch 0 image downloads, got {p2:?}"
            );
            assert_eq!(
                p2.iter()
                    .filter(|r| r.contains("/public/collection/v1.1/search"))
                    .count(),
                1,
                "cancelling during metadata lookup must not start the next query term, got {p2:?}"
            );
        }

        task.abort();
    }
}
