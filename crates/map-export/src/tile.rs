use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Arc;
use std::time::Duration;

use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use tiny_skia::{Pixmap, PremultipliedColorU8};
use tokio::sync::Semaphore;

use crate::crs::{CanvasGeometry, TileGrid};
use crate::spec::{PrintBasemapSpec, WEB_MERCATOR_HALF_WORLD, WEB_MERCATOR_WORLD_SIZE};
use crate::MapExportError;

pub const TILE_LRU_CAPACITY: usize = 256;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TileKey {
    pub z: u8,
    pub x: u32,
    pub y: u32,
}

#[derive(Debug, Clone)]
pub struct DecodedTile {
    /// Straight RGBA8 256x256 buffer (262,144 bytes).
    pub rgba: Vec<u8>,
}

pub struct TileLruCache {
    capacity: usize,
    map: HashMap<TileKey, Arc<DecodedTile>>,
    order: VecDeque<TileKey>,
}

impl TileLruCache {
    pub fn new(capacity: usize) -> Self {
        Self {
            capacity: capacity.max(1),
            map: HashMap::with_capacity(capacity.max(1)),
            order: VecDeque::with_capacity(capacity.max(1)),
        }
    }

    pub fn get(&mut self, key: &TileKey) -> Option<Arc<DecodedTile>> {
        let val = self.map.get(key).cloned()?;
        if let Some(pos) = self.order.iter().position(|k| k == key) {
            self.order.remove(pos);
        }
        self.order.push_back(*key);
        Some(val)
    }

    pub fn insert(&mut self, key: TileKey, tile: Arc<DecodedTile>) {
        if self.map.contains_key(&key) {
            if let Some(pos) = self.order.iter().position(|k| k == &key) {
                self.order.remove(pos);
            }
            self.order.push_back(key);
            self.map.insert(key, tile);
            return;
        }
        if self.map.len() >= self.capacity {
            if let Some(evicted) = self.order.pop_front() {
                self.map.remove(&evicted);
            }
        }
        self.order.push_back(key);
        self.map.insert(key, tile);
    }
}

pub struct TileStore {
    cache_root: PathBuf,
    provider_hash: String,
    lru: TileLruCache,
    failed_keys: HashMap<TileKey, ()>,
}

impl TileStore {
    pub fn new(basemap: &PrintBasemapSpec, default_cache_dir: Option<&Path>) -> Self {
        let base = basemap
            .cache_dir
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(PathBuf::from)
            .or_else(|| default_cache_dir.map(Path::to_path_buf))
            .unwrap_or_else(|| std::env::temp_dir().join("dbstudio-map-print-tiles"));
        let provider_hash = format!("{:016x}", fnv1a_64(basemap.url_template.trim().as_bytes()));
        Self {
            cache_root: base,
            provider_hash,
            lru: TileLruCache::new(TILE_LRU_CAPACITY),
            failed_keys: HashMap::new(),
        }
    }

    pub fn tile_cache_path(&self, key: TileKey) -> PathBuf {
        self.cache_root
            .join(&self.provider_hash)
            .join(key.z.to_string())
            .join(key.x.to_string())
            .join(format!("{}.tile", key.y))
    }

    pub fn mark_failed(&mut self, key: TileKey) {
        self.failed_keys.insert(key, ());
    }

    pub fn get_tile(&mut self, key: TileKey) -> Option<Arc<DecodedTile>> {
        if self.failed_keys.contains_key(&key) {
            return None;
        }
        if let Some(hit) = self.lru.get(&key) {
            return Some(hit);
        }
        let path = self.tile_cache_path(key);
        let bytes = std::fs::read(&path).ok()?;
        let decoded = decode_tile_rgba(&bytes)?;
        let arc = Arc::new(decoded);
        self.lru.insert(key, arc.clone());
        Some(arc)
    }
}

pub fn format_tile_url(basemap: &PrintBasemapSpec, key: TileKey) -> String {
    let sub = if basemap.subdomains.is_empty() {
        ""
    } else {
        let idx = ((key.x as usize) + (key.y as usize)) % basemap.subdomains.len();
        basemap.subdomains[idx].as_str()
    };
    basemap
        .url_template
        .replace("{z}", &key.z.to_string())
        .replace("{x}", &key.x.to_string())
        .replace("{y}", &key.y.to_string())
        .replace("{s}", sub)
}

fn fnv1a_64(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in bytes {
        hash ^= b as u64;
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    hash
}

fn decode_tile_rgba(bytes: &[u8]) -> Option<DecodedTile> {
    let img = image::load_from_memory(bytes).ok()?;
    let rgba = if img.width() == 256 && img.height() == 256 {
        img.to_rgba8().into_raw()
    } else {
        image::imageops::resize(&img.to_rgba8(), 256, 256, image::imageops::FilterType::Triangle)
            .into_raw()
    };
    Some(DecodedTile { rgba })
}

pub struct PrefetchReport {
    pub tiles_done: u32,
    pub failed_tiles: u32,
}

pub fn prefetch_tiles<F>(
    basemap: &PrintBasemapSpec,
    grid: TileGrid,
    store: &mut TileStore,
    cancel: &Arc<AtomicBool>,
    mut on_progress: F,
) -> Result<PrefetchReport, MapExportError>
where
    F: FnMut(u32, u32, u32),
{
    let total = grid.tiles_total.min(u32::MAX as u64) as u32;
    let mut keys = Vec::with_capacity(total as usize);
    for y in grid.y_min..=grid.y_max {
        for x in grid.x_min..=grid.x_max {
            keys.push(TileKey {
                z: grid.zoom,
                x,
                y,
            });
        }
    }

    let mut headers = HeaderMap::new();
    for (k, v) in &basemap.headers {
        if let (Ok(name), Ok(val)) = (
            HeaderName::from_bytes(k.trim().as_bytes()),
            HeaderValue::from_str(v),
        ) {
            headers.insert(name, val);
        }
    }

    let timeout = Duration::from_secs(basemap.timeout_sec.clamp(3, 120));
    let client = reqwest::Client::builder()
        .use_rustls_tls()
        .default_headers(headers)
        .timeout(timeout)
        .build()
        .map_err(|e| MapExportError::Network(format!("Failed to build HTTP client: {e}")))?;

    let concurrency = basemap.max_concurrency.clamp(1, 16);
    let retries = basemap.retries.min(5);

    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(concurrency.min(4).max(1))
        .enable_all()
        .build()
        .map_err(|e| MapExportError::Network(format!("Failed to create Tokio runtime: {e}")))?;

    let done_counter = Arc::new(AtomicU32::new(0));
    let fail_counter = Arc::new(AtomicU32::new(0));
    let sem = Arc::new(Semaphore::new(concurrency));

    let failed_list: Vec<TileKey> = rt.block_on(async {
        let mut handles = Vec::with_capacity(keys.len());
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<(TileKey, bool)>();

        for key in keys {
            if cancel.load(Ordering::Relaxed) {
                break;
            }
            let cache_path = store.tile_cache_path(key);
            let url = format_tile_url(basemap, key);
            let client = client.clone();
            let sem = sem.clone();
            let cancel = cancel.clone();
            let tx = tx.clone();

            handles.push(tokio::spawn(async move {
                if cancel.load(Ordering::Relaxed) {
                    return;
                }
                let ok = fetch_single_tile(&client, &sem, &url, &cache_path, retries, &cancel).await;
                let _ = tx.send((key, ok));
            }));
        }
        drop(tx);

        let mut failed_keys = Vec::new();
        let mut recv_closed = false;
        while !recv_closed {
            if cancel.load(Ordering::Relaxed) {
                break;
            }
            match tokio::time::timeout(Duration::from_millis(80), rx.recv()).await {
                Ok(Some((key, ok))) => {
                    let done = done_counter.fetch_add(1, Ordering::Relaxed) + 1;
                    let fails = if ok {
                        fail_counter.load(Ordering::Relaxed)
                    } else {
                        failed_keys.push(key);
                        fail_counter.fetch_add(1, Ordering::Relaxed) + 1
                    };
                    on_progress(done, total, fails);
                }
                Ok(None) => {
                    recv_closed = true;
                }
                Err(_) => {
                    // Timeout tick to re-check cancel flag
                }
            }
        }

        for h in handles {
            if cancel.load(Ordering::Relaxed) {
                h.abort();
            } else {
                let _ = h.await;
            }
        }
        failed_keys
    });

    if cancel.load(Ordering::Relaxed) {
        return Err(MapExportError::Cancelled);
    }

    for fk in failed_list {
        store.mark_failed(fk);
    }

    Ok(PrefetchReport {
        tiles_done: done_counter.load(Ordering::Relaxed),
        failed_tiles: fail_counter.load(Ordering::Relaxed),
    })
}

async fn fetch_single_tile(
    client: &reqwest::Client,
    sem: &Semaphore,
    url: &str,
    cache_path: &Path,
    retries: u32,
    cancel: &Arc<AtomicBool>,
) -> bool {
    if cache_path.is_file() {
        if let Ok(bytes) = std::fs::read(cache_path) {
            if !bytes.is_empty() && decode_tile_rgba(&bytes).is_some() {
                return true;
            }
        }
        let _ = std::fs::remove_file(cache_path);
    }

    let _permit = match sem.acquire().await {
        Ok(p) => p,
        Err(_) => return false,
    };

    for attempt in 0..=retries {
        if cancel.load(Ordering::Relaxed) {
            return false;
        }

        let resp_res = client.get(url).send().await;

        let should_retry;
        match resp_res {
            Ok(resp) => {
                let status = resp.status();
                if status.is_success() {
                    if let Ok(bytes) = resp.bytes().await {
                        if decode_tile_rgba(&bytes).is_some() {
                            if let Some(parent) = cache_path.parent() {
                                let _ = std::fs::create_dir_all(parent);
                            }
                            let tmp = cache_path.with_extension("tile.tmp");
                            if std::fs::write(&tmp, &bytes).is_ok() {
                                let _ = std::fs::rename(&tmp, cache_path);
                            }
                            return true;
                        }
                    }
                    // Decode failure or body read error on 200 OK
                    return false;
                } else if status.as_u16() == 429 || status.is_server_error() {
                    should_retry = attempt < retries;
                } else {
                    // 401/403/404 and other 4xx: do not retry needlessly
                    return false;
                }
            }
            Err(_) => {
                should_retry = attempt < retries;
            }
        }

        if !should_retry {
            break;
        }

        let backoff_ms = 300u64.saturating_mul(1u64 << attempt.min(5));
        let mut waited = 0u64;
        while waited < backoff_ms {
            if cancel.load(Ordering::Relaxed) {
                return false;
            }
            let step = (backoff_ms - waited).min(50);
            tokio::time::sleep(Duration::from_millis(step)).await;
            waited += step;
        }
    }

    false
}

/// Composites basemap tiles intersecting the current horizontal band `[y_start, y_end)`
/// into `pixmap` (which covers `width_px x band_rows` in premultiplied RGBA).
pub fn render_basemap_band(
    pixmap: &mut Pixmap,
    geom: &CanvasGeometry,
    basemap: &PrintBasemapSpec,
    store: &mut TileStore,
    y_start: u32,
    band_rows: u32,
) {
    if !basemap.is_enabled() {
        return;
    }
    let Some(zoom) = geom.resolved_zoom else {
        return;
    };
    let opacity = basemap.opacity.clamp(0.0, 1.0);
    if opacity <= 0.0 {
        return;
    }

    let map = geom.map_rect;
    let map_y_start = map.y.max(y_start);
    let map_y_end = map.y.saturating_add(map.h).min(y_start.saturating_add(band_rows));
    if map_y_start >= map_y_end || map.w == 0 {
        return;
    }

    let n = 1u64 << zoom.min(22);
    let h = WEB_MERCATOR_HALF_WORLD;
    let tile_span = WEB_MERCATOR_WORLD_SIZE / (n as f64);
    let fit_min_mx = geom.fitted_extent_3857[0];
    let fit_max_my = geom.fitted_extent_3857[3];
    let mpp = geom.meters_per_px;

    let map_x_start = map.x;
    let map_x_end = map.x.saturating_add(map.w).min(pixmap.width());
    if map_x_start >= map_x_end {
        return;
    }

    // Precompute X tile index + local coordinate per map column
    let cols = (map_x_end - map_x_start) as usize;
    let mut col_tx: Vec<i64> = Vec::with_capacity(cols);
    let mut col_lx: Vec<f64> = Vec::with_capacity(cols);
    for px in map_x_start..map_x_end {
        let mx = fit_min_mx + ((px as f64 + 0.5) - map.x as f64) * mpp;
        let gx = ((mx + h) / tile_span) * 256.0;
        let tx = (gx / 256.0).floor() as i64;
        let lx = gx - (tx as f64) * 256.0 - 0.5;
        col_tx.push(tx);
        col_lx.push(lx);
    }

    let pix_width = pixmap.width() as usize;
    let pixels = pixmap.pixels_mut();

    for py in map_y_start..map_y_end {
        let my = fit_max_my - ((py as f64 + 0.5) - map.y as f64) * mpp;
        let gy = ((h - my) / tile_span) * 256.0;
        let ty = (gy / 256.0).floor() as i64;
        if ty < 0 || ty >= n as i64 {
            continue;
        }
        let ly = (gy - (ty as f64) * 256.0 - 0.5).clamp(0.0, 255.0);
        let y0 = ly.floor() as usize;
        let y1 = (y0 + 1).min(255);
        let wy = (ly - y0 as f64) as f32;
        let wy_inv = 1.0 - wy;

        let local_row = (py - y_start) as usize;
        let row_offset = local_row * pix_width;

        let mut cached_tx: i64 = i64::MIN;
        let mut cached_tile: Option<Arc<DecodedTile>> = None;

        for (i, px) in (map_x_start..map_x_end).enumerate() {
            let tx = col_tx[i];
            if tx < 0 || tx >= n as i64 {
                continue;
            }
            if tx != cached_tx {
                cached_tx = tx;
                cached_tile = store.get_tile(TileKey {
                    z: zoom,
                    x: tx as u32,
                    y: ty as u32,
                });
            }
            let Some(ref tile) = cached_tile else {
                continue;
            };

            let lx = col_lx[i].clamp(0.0, 255.0);
            let x0 = lx.floor() as usize;
            let x1 = (x0 + 1).min(255);
            let wx = (lx - x0 as f64) as f32;
            let wx_inv = 1.0 - wx;

            let i00 = (y0 * 256 + x0) * 4;
            let i10 = (y0 * 256 + x1) * 4;
            let i01 = (y1 * 256 + x0) * 4;
            let i11 = (y1 * 256 + x1) * 4;

            let w00 = wx_inv * wy_inv;
            let w10 = wx * wy_inv;
            let w01 = wx_inv * wy;
            let w11 = wx * wy;

            let rgba = &tile.rgba;
            let sr = rgba[i00] as f32 * w00
                + rgba[i10] as f32 * w10
                + rgba[i01] as f32 * w01
                + rgba[i11] as f32 * w11;
            let sg = rgba[i00 + 1] as f32 * w00
                + rgba[i10 + 1] as f32 * w10
                + rgba[i01 + 1] as f32 * w01
                + rgba[i11 + 1] as f32 * w11;
            let sb = rgba[i00 + 2] as f32 * w00
                + rgba[i10 + 2] as f32 * w10
                + rgba[i01 + 2] as f32 * w01
                + rgba[i11 + 2] as f32 * w11;
            let sa = (rgba[i00 + 3] as f32 * w00
                + rgba[i10 + 3] as f32 * w10
                + rgba[i01 + 3] as f32 * w01
                + rgba[i11 + 3] as f32 * w11)
                / 255.0
                * opacity;

            if sa <= 0.001 {
                continue;
            }

            let dst_idx = row_offset + (px as usize);
            if sa >= 0.999 {
                let r = sr.round().clamp(0.0, 255.0) as u8;
                let g = sg.round().clamp(0.0, 255.0) as u8;
                let b = sb.round().clamp(0.0, 255.0) as u8;
                if let Some(c) = PremultipliedColorU8::from_rgba(r, g, b, 255) {
                    pixels[dst_idx] = c;
                }
            } else {
                let dst = pixels[dst_idx];
                let inv_a = 1.0 - sa;
                let out_a = (sa + (dst.alpha() as f32 / 255.0) * inv_a).clamp(0.0, 1.0);
                let out_r = (sr * sa + dst.red() as f32 * inv_a)
                    .round()
                    .clamp(0.0, 255.0) as u8;
                let out_g = (sg * sa + dst.green() as f32 * inv_a)
                    .round()
                    .clamp(0.0, 255.0) as u8;
                let out_b = (sb * sa + dst.blue() as f32 * inv_a)
                    .round()
                    .clamp(0.0, 255.0) as u8;
                let a_u8 = (out_a * 255.0).round().clamp(0.0, 255.0) as u8;
                // Clamp premultiplied components to <= a_u8
                let pm = PremultipliedColorU8::from_rgba(
                    out_r.min(a_u8),
                    out_g.min(a_u8),
                    out_b.min(a_u8),
                    a_u8,
                )
                .unwrap_or(dst);
                pixels[dst_idx] = pm;
            }
        }
    }
}
