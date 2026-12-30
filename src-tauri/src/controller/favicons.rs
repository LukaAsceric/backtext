use base64::Engine as _;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const MAX_FAVICON_BYTES: usize = 128 * 1024;
const HIT_TTL_SECS: u64 = 14 * 24 * 3600;
const MISS_TTL_SECS: u64 = 24 * 3600;
const MAX_BATCH_DOMAINS: usize = 24;

#[derive(Debug, Serialize, Deserialize)]
struct DiskFaviconCacheEntry {
    domain: String,
    data_url: Option<String>,
    fetched_at_unix: u64,
}

fn now_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Strictly validates that `raw` is a public, non-local corporate hostname suitable for
/// fetching a company favicon (rejects IP literals, `localhost`, `.local`, `.internal`,
/// `.lan`, `.home`, paths, ports, and non-ASCII/control characters).
pub fn normalize_public_domain(raw: &str) -> Option<String> {
    let trimmed = raw.trim().trim_end_matches('.').to_ascii_lowercase();
    if trimmed.is_empty() || trimmed.len() > 128 || !trimmed.contains('.') {
        return None;
    }
    if trimmed.parse::<IpAddr>().is_ok() {
        return None;
    }
    if trimmed.contains('/')
        || trimmed.contains(':')
        || trimmed.contains('@')
        || trimmed.contains('?')
        || trimmed.contains('#')
        || trimmed.contains(' ')
    {
        return None;
    }
    let labels: Vec<&str> = trimmed.split('.').collect();
    if labels.len() < 2 {
        return None;
    }
    for label in &labels {
        if label.is_empty()
            || label.len() > 63
            || label.starts_with('-')
            || label.ends_with('-')
            || !label
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        {
            return None;
        }
    }
    let tld = *labels.last()?;
    if tld.len() < 2
        || tld.bytes().all(|b| b.is_ascii_digit())
        || matches!(
            tld,
            "local"
                | "localhost"
                | "internal"
                | "lan"
                | "home"
                | "corp"
                | "localdomain"
                | "invalid"
                | "test"
                | "example"
        )
    {
        return None;
    }
    Some(trimmed)
}

/// Sniffs safe raster image MIME type directly from file magic bytes (strictly rejects SVG/HTML/JS).
pub fn sniff_safe_raster_mime(bytes: &[u8]) -> Option<&'static str> {
    if bytes.len() < 16 || bytes.len() > MAX_FAVICON_BYTES {
        return None;
    }
    // PNG
    if bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]) {
        return Some("image/png");
    }
    // JPEG
    if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        return Some("image/jpeg");
    }
    // WebP ("RIFF....WEBP")
    if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        return Some("image/webp");
    }
    // ICO (00 00 01 00 + at least 1 icon directory entry)
    if bytes.len() >= 22 && bytes[0..4] == [0x00, 0x00, 0x01, 0x00] {
        let count = u16::from_le_bytes([bytes[4], bytes[5]]);
        if count > 0 {
            return Some("image/x-icon");
        }
    }
    // GIF87a / GIF89a
    if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        return Some("image/gif");
    }
    None
}

fn cache_file_path(cache_dir: &Path, domain: &str) -> PathBuf {
    let mut hasher = Sha256::new();
    hasher.update(domain.as_bytes());
    let hex = format!("{:x}", hasher.finalize());
    cache_dir.join(format!("{}.json", &hex[..24]))
}

fn read_disk_cache(cache_dir: &Path, domain: &str) -> Option<Option<String>> {
    let path = cache_file_path(cache_dir, domain);
    let raw = std::fs::read_to_string(path).ok()?;
    let entry: DiskFaviconCacheEntry = serde_json::from_str(&raw).ok()?;
    if entry.domain != domain {
        return None;
    }
    let age = now_unix_secs().saturating_sub(entry.fetched_at_unix);
    let ttl = if entry.data_url.is_some() {
        HIT_TTL_SECS
    } else {
        MISS_TTL_SECS
    };
    if age > ttl {
        return None;
    }
    Some(entry.data_url)
}

fn write_disk_cache(cache_dir: &Path, domain: &str, data_url: &Option<String>) {
    if std::fs::create_dir_all(cache_dir).is_err() {
        return;
    }
    let entry = DiskFaviconCacheEntry {
        domain: domain.to_string(),
        data_url: data_url.clone(),
        fetched_at_unix: now_unix_secs(),
    };
    if let Ok(json) = serde_json::to_string(&entry) {
        let _ = std::fs::write(cache_file_path(cache_dir, domain), json);
    }
}

async fn try_fetch_raster_data_url(
    http: &reqwest::Client,
    url: &str,
    timeout: Duration,
    min_bytes: usize,
) -> Option<String> {
    let resp = tokio::time::timeout(
        timeout,
        http.get(url)
            .header("User-Agent", "backtext-desktop/1.9")
            .send(),
    )
    .await
    .ok()?
    .ok()?;
    if !resp.status().is_success() {
        return None;
    }
    if let Some(len) = resp.content_length() {
        if len as usize > MAX_FAVICON_BYTES {
            return None;
        }
    }
    let bytes = tokio::time::timeout(timeout, resp.bytes())
        .await
        .ok()?
        .ok()?;
    if bytes.len() < min_bytes || bytes.len() > MAX_FAVICON_BYTES {
        return None;
    }
    let mime = sniff_safe_raster_mime(&bytes)?;
    let encoded = base64::engine::general_purpose::STANDARD.encode(&bytes);
    Some(format!("data:{mime};base64,{encoded}"))
}

async fn fetch_single_domain_favicon(http: &reqwest::Client, domain: &str) -> Option<String> {
    // 1. Prefer direct apple-touch-icon on the company's own HTTPS origin (crisp PNG, no 3rd party)
    let direct_apple = format!("https://{domain}/apple-touch-icon.png");
    if let Some(data_url) =
        try_fetch_raster_data_url(http, &direct_apple, Duration::from_millis(2200), 120).await
    {
        return Some(data_url);
    }
    // 2. Fallback: high-res 64px PNG favicon service (handles redirects/root domain resolution reliably)
    let s2_url = format!("https://www.google.com/s2/favicons?domain={domain}&sz=64");
    if let Some(data_url) =
        try_fetch_raster_data_url(http, &s2_url, Duration::from_millis(2800), 220).await
    {
        return Some(data_url);
    }
    // 3. Direct /favicon.ico fallback
    let direct_ico = format!("https://{domain}/favicon.ico");
    try_fetch_raster_data_url(http, &direct_ico, Duration::from_millis(2200), 64).await
}

pub async fn resolve_company_favicons(
    http: &reqwest::Client,
    mem_cache: &parking_lot::Mutex<HashMap<String, Option<String>>>,
    cache_dir: &Path,
    raw_domains: Vec<String>,
) -> HashMap<String, Option<String>> {
    let mut results = HashMap::new();
    let mut to_fetch = Vec::new();

    for raw in raw_domains.into_iter().take(MAX_BATCH_DOMAINS) {
        let Some(domain) = normalize_public_domain(&raw) else {
            continue;
        };
        if results.contains_key(&domain) || to_fetch.contains(&domain) {
            continue;
        }
        if let Some(cached) = mem_cache.lock().get(&domain).cloned() {
            results.insert(domain, cached);
            continue;
        }
        if let Some(disk_cached) = read_disk_cache(cache_dir, &domain) {
            mem_cache.lock().insert(domain.clone(), disk_cached.clone());
            results.insert(domain, disk_cached);
            continue;
        }
        to_fetch.push(domain);
    }

    if to_fetch.is_empty() {
        return results;
    }

    // Fetch missing domains concurrently (bounded batch, each with tight timeout)
    let mut handles = Vec::with_capacity(to_fetch.len());
    for domain in to_fetch {
        let client = http.clone();
        handles.push(tokio::spawn(async move {
            let icon = fetch_single_domain_favicon(&client, &domain).await;
            (domain, icon)
        }));
    }

    for handle in handles {
        if let Ok((domain, icon)) = handle.await {
            write_disk_cache(cache_dir, &domain, &icon);
            mem_cache.lock().insert(domain.clone(), icon.clone());
            results.insert(domain, icon);
        }
    }

    results
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn domain_validator_accepts_public_domains_and_blocks_ssrf_targets() {
        assert_eq!(
            normalize_public_domain("  Siemens.COM. "),
            Some("siemens.com".into())
        );
        assert_eq!(
            normalize_public_domain("sub.example-corp.co.uk"),
            Some("sub.example-corp.co.uk".into())
        );
        assert_eq!(normalize_public_domain("localhost"), None);
        assert_eq!(normalize_public_domain("127.0.0.1"), None);
        assert_eq!(normalize_public_domain("192.168.1.10"), None);
        assert_eq!(normalize_public_domain("printer.local"), None);
        assert_eq!(normalize_public_domain("wiki.internal"), None);
        assert_eq!(normalize_public_domain("evil.com/path"), None);
        assert_eq!(normalize_public_domain("user@siemens.com"), None);
    }

    #[test]
    fn raster_sniffer_accepts_png_and_rejects_svg_or_html() {
        let mut png = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
        png.extend_from_slice(&[0u8; 32]);
        assert_eq!(sniff_safe_raster_mime(&png), Some("image/png"));

        let svg = b"<svg xmlns=\"http://www.w3.org/2000/svg\"><script>alert(1)</script></svg>";
        assert_eq!(sniff_safe_raster_mime(svg), None);

        let html = b"<!DOCTYPE html><html><body>404</body></html>";
        assert_eq!(sniff_safe_raster_mime(html), None);
    }
}
