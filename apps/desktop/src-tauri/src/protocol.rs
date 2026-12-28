use sonora_store::{ArtworkService, CoverSize, Database};
use tauri::http::{header, Response, StatusCode};
use url::Url;

/// Handles `sonora-img://localhost/cover/{hash}?size=256|800` requests asynchronously.
/// Checks local WebP cache first; on miss, resolves the original URL from SQLite, downloads
/// with `Referer: https://www.bilibili.com/`, caches both sizes, and persists track palette.
pub async fn handle_sonora_img_async(
    artwork: &ArtworkService,
    db: &Database,
    uri_str: &str,
) -> Response<Vec<u8>> {
    let parsed = match Url::parse(uri_str) {
        Ok(u) => u,
        Err(_) => return not_found(),
    };

    let segments: Vec<&str> = parsed
        .path_segments()
        .map(|s| s.collect())
        .unwrap_or_default();
    if segments.len() < 2 || segments[0] != "cover" {
        return not_found();
    }
    let hash = segments[1];
    let size = parsed
        .query_pairs()
        .find(|(k, _)| k == "size")
        .map(|(_, v)| {
            if v == "800" {
                CoverSize::Large800
            } else {
                CoverSize::Thumb256
            }
        })
        .unwrap_or(CoverSize::Thumb256);

    if let Some(bytes) = artwork
        .read_cached_cover_sync(hash, size)
        .or_else(|| artwork.read_cached_cover_sync(hash, CoverSize::Thumb256))
    {
        return webp_response(bytes);
    }

    if let Ok(Some(remote_url)) = db.get_cover_url_by_hash(hash).await {
        if let Ok((_, bytes, _)) = artwork.fetch_or_get_cover(&remote_url, size).await {
            return webp_response(bytes);
        }
    }

    not_found()
}

fn webp_response(data: Vec<u8>) -> Response<Vec<u8>> {
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "image/webp")
        .header(header::CACHE_CONTROL, "public, max-age=31536000, immutable")
        .body(data)
        .unwrap_or_else(|_| not_found())
}

fn not_found() -> Response<Vec<u8>> {
    Response::builder()
        .status(StatusCode::NOT_FOUND)
        .header(header::CONTENT_TYPE, "text/plain")
        .body(b"cover not cached".to_vec())
        .unwrap()
}
