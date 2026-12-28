//! Lazy thumbnail decoding for image files in the list.
//!
//! Thumbnails are requested only for rows the virtualized list actually
//! renders (i.e. visible ones), decoded on the background executor, and
//! delivered back as gpui `RenderImage`s. A row scrolled past before its
//! request fires costs nothing. At most two decodes per workspace run at once;
//! there is no backlog of offscreen files. Completion triggers a render, where
//! currently visible rows can claim the next slot. Decodes already in flight
//! finish and warm the bounded cache. Large/corrupt images keep their file icon.

use std::collections::HashMap;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context as _, Result};
use gpui::RenderImage;

/// Longest edge of a generated thumbnail, in physical pixels. Sized for
/// the largest grid card (block 4); the list view downscales it, which
/// stays crisp, whereas upscaling a tiny thumbnail into a card would not.
pub const THUMBNAIL_EDGE: u32 = 128;
/// Longest edge of a Space-bar preview image: a 4K window's width, so a
/// maximised viewer stays sharp without holding full camera resolution.
// Only the Windows preview window draws images itself so far.
#[cfg_attr(not(windows), allow(dead_code))]
pub const PREVIEW_EDGE: u32 = 3840;

/// At capacity, completed entries are cleared; active jobs keep their slots.
pub const CACHE_CAP: usize = 512;
pub const MAX_IN_FLIGHT: usize = 2;
const MAX_FILE_BYTES: u64 = 64 * 1024 * 1024;
const MAX_DECODE_BYTES: u64 = 128 * 1024 * 1024;
const MAX_DIMENSION: u32 = 32_768;

/// A decoded preview with a video's length.
pub type Thumbnail = (Arc<RenderImage>, Option<Duration>);

#[derive(Clone)]
pub enum ThumbnailState {
    Loading,
    /// The preview, and how long the clip is if it is a video that says.
    Ready(Arc<RenderImage>, Option<Duration>),
    Failed,
}

/// Owns admission as well as storage, so rendering cannot accidentally launch
/// unlimited decodes or evict the bookkeeping for an active request.
#[derive(Default)]
pub struct Cache {
    entries: HashMap<PathBuf, ThumbnailState>,
    in_flight: usize,
}

impl Cache {
    pub fn get(&self, path: &Path) -> Option<&ThumbnailState> {
        self.entries.get(path)
    }

    pub fn start(&mut self, path: &Path) -> bool {
        if self.entries.contains_key(path) || self.in_flight >= MAX_IN_FLIGHT {
            return false;
        }
        if self.entries.len() >= CACHE_CAP {
            // Preserve every active request. Old completions cannot repopulate
            // a cleared cache past its cap or start a duplicate decode.
            self.entries
                .retain(|_, state| matches!(state, ThumbnailState::Loading));
        }
        self.entries
            .insert(path.to_path_buf(), ThumbnailState::Loading);
        self.in_flight += 1;
        true
    }

    /// No decode is running.
    pub fn is_idle(&self) -> bool {
        self.in_flight == 0
    }

    pub fn finish(&mut self, path: &Path, decoded: Result<Thumbnail>) {
        let Some(state @ ThumbnailState::Loading) = self.entries.get_mut(path) else {
            return; // unknown or already completed request
        };
        *state = match decoded {
            Ok((image, length)) => ThumbnailState::Ready(image, length),
            Err(_) => ThumbnailState::Failed,
        };
        self.in_flight = self.in_flight.saturating_sub(1);
    }
}

/// Decode `path` and downscale to a thumbnail. Blocking — call on the
/// background executor.
pub fn decode_thumbnail(path: &Path) -> Result<Arc<RenderImage>> {
    // Only the isolated, synchronous decoder is recoverable. No UI state,
    // shared mutation, native callbacks, or app-wide panic suppression here.
    decoder_result(|| decode_image(path, THUMBNAIL_EDGE, true))
}

/// Decode `path` for the full preview window, within the same input and
/// allocation limits as thumbnails. Blocking — call on the background
/// executor.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn decode_preview(path: &Path) -> Result<Arc<RenderImage>> {
    decoder_result(|| decode_image(path, PREVIEW_EDGE, false))
}

/// Decode `path`'s preview and read a video's length. Blocking — call on
/// the background executor.
pub fn load(path: &Path) -> Result<Thumbnail> {
    let image = load_thumbnail(path)?;
    Ok((image, video_length(path)))
}

/// How long an MP4 or QuickTime clip runs, from its movie header. Other
/// containers (and damaged files) have no length here, never an error.
fn video_length(path: &Path) -> Option<Duration> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    if !matches!(ext.as_str(), "mp4" | "m4v" | "mov") {
        return None;
    }
    movie_length(&mut std::fs::File::open(path).ok()?)
}

/// Walk ISO base media boxes to `moov/mvhd` (ISO/IEC 14496-12 §8.2.2),
/// seeking over everything else so a multi-GB clip costs a few reads.
/// Assumes big-endian `size, type` headers, with 1 meaning a 64-bit size
/// follows and 0 "to the end of the file".
fn movie_length(file: &mut (impl Read + Seek)) -> Option<Duration> {
    // Far more top-level boxes than a real file has; bounds a hostile one.
    for _ in 0..256 {
        let mut header = [0u8; 8];
        file.read_exact(&mut header).ok()?;
        let mut body = match u32::from_be_bytes(header[..4].try_into().ok()?) {
            1 => {
                let mut large = [0u8; 8];
                file.read_exact(&mut large).ok()?;
                u64::from_be_bytes(large).checked_sub(16)?
            }
            size => u64::from(size).checked_sub(8)?,
        };
        match &header[4..] {
            b"moov" => continue, // its children come next
            b"mvhd" => {
                let mut head = [0u8; 32];
                let len = body.min(32) as usize;
                file.read_exact(&mut head[..len]).ok()?;
                let u32_at =
                    |at: usize| Some(u32::from_be_bytes(head.get(at..at + 4)?.try_into().ok()?));
                // Version 1 widens the two dates and the duration to 64 bits.
                let (scale, units) = if head[0] == 1 {
                    let high = u64::from(u32_at(24)?) << 32;
                    (u32_at(20)?, high | u64::from(u32_at(28)?))
                } else {
                    (u32_at(12)?, u64::from(u32_at(16)?))
                };
                // All ones: the writer didn't know.
                if scale == 0 || units == 0 || units == u64::MAX || units == u64::from(u32::MAX) {
                    return None;
                }
                return Some(Duration::from_secs(units / u64::from(scale)));
            }
            _ => {}
        }
        while body > 0 {
            let step = body.min(i64::MAX as u64);
            file.seek(SeekFrom::Current(step as i64)).ok()?;
            body -= step;
        }
    }
    None
}

/// Production routing. Pure Rust decoding remains separately measurable.
pub fn load_thumbnail(path: &Path) -> Result<Arc<RenderImage>> {
    #[cfg(windows)]
    {
        use filex::platform_preview::{policy, thumbnail};
        let dimensions = if matches!(policy::extension(path).as_str(), "jpg" | "jpeg") {
            image::image_dimensions(path).ok()
        } else {
            None
        };
        if policy::shell_first(path, dimensions) {
            match thumbnail(path) {
                Ok(pixels) => {
                    return Ok(Arc::new(RenderImage::new(vec![image::Frame::new(pixels)])));
                }
                Err(error) if !policy::rust_image(path) => return Err(error),
                Err(_) => {} // A failed native large-image request can use Rust's limits.
            }
        }
    }
    decode_thumbnail(path)
}

fn decoder_result<T>(decode: impl FnOnce() -> Result<T> + std::panic::UnwindSafe) -> Result<T> {
    std::panic::catch_unwind(decode).map_err(|_| anyhow::anyhow!("thumbnail decoder panicked"))?
}

/// `enlarge`: also scale sources smaller than `edge` up to it (thumbnails
/// fill their cell); previews show small images at their own size.
fn decode_image(path: &Path, edge: u32, enlarge: bool) -> Result<Arc<RenderImage>> {
    let metadata = std::fs::metadata(path)?;
    anyhow::ensure!(metadata.is_file(), "thumbnail source is not a regular file");
    anyhow::ensure!(
        metadata.len() <= MAX_FILE_BYTES,
        "thumbnail source exceeds size limit"
    );
    let mut reader = image::ImageReader::open(path)?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_DIMENSION);
    limits.max_image_height = Some(MAX_DIMENSION);
    // ImageReader checks output-buffer size before allocation. Codec-internal
    // allocations are best-effort limited, not an OS-enforced memory sandbox.
    limits.max_alloc = Some(MAX_DECODE_BYTES);
    reader.limits(limits);
    let decoded = reader
        .decode()
        .with_context(|| format!("decoding {}", path.display()))?;
    let decoded = if enlarge || decoded.width().max(decoded.height()) > edge {
        decoded.thumbnail(edge, edge)
    } else {
        decoded
    };
    let mut rgba = decoded.to_rgba8();
    // gpui's RenderImage is BGRA in an RGBA container: swap channels.
    for pixel in rgba.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
    let frame = image::Frame::new(rgba);
    Ok(Arc::new(RenderImage::new(vec![frame])))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn movie_length_comes_from_the_movie_header() {
        let boxed = |kind: &[u8; 4], body: &[u8]| {
            let mut out = (body.len() as u32 + 8).to_be_bytes().to_vec();
            out.extend_from_slice(kind);
            out.extend_from_slice(body);
            out
        };
        // Version 0: flags, two dates, timescale 600, 247 s.
        let mut header = vec![0u8; 12];
        header.extend_from_slice(&600u32.to_be_bytes());
        header.extend_from_slice(&(600u32 * 247).to_be_bytes());
        header.extend_from_slice(&[0; 80]);
        let mut clip = boxed(b"ftyp", b"isom");
        clip.extend(boxed(b"mdat", &[7; 1000]));
        clip.extend(boxed(b"moov", &boxed(b"mvhd", &header)));
        let length = |bytes: &[u8]| movie_length(&mut std::io::Cursor::new(bytes));
        assert_eq!(length(&clip), Some(Duration::from_secs(247)));
        // Version 1: 64-bit dates and duration.
        let mut wide = vec![1u8, 0, 0, 0];
        wide.extend_from_slice(&[0; 16]);
        wide.extend_from_slice(&1000u32.to_be_bytes());
        wide.extend_from_slice(&3_723_000u64.to_be_bytes());
        let clip = boxed(b"moov", &boxed(b"mvhd", &wide));
        assert_eq!(length(&clip), Some(Duration::from_secs(3723)));
        // Cut short, empty and nonsense sizes all say "unknown".
        assert_eq!(length(&clip[..20]), None);
        assert_eq!(length(&[]), None);
        assert_eq!(length(&[0, 0, 0, 3, b'm', b'o', b'o', b'v']), None);
    }

    fn failed() -> Result<Thumbnail> {
        Err(anyhow::anyhow!("injected decode failure"))
    }

    #[test]
    fn admission_caps_work_without_queueing_or_duplicating_paths() {
        let mut cache = Cache::default();
        assert!(cache.start(Path::new("a")));
        assert!(!cache.start(Path::new("a")));
        assert!(cache.start(Path::new("b")));
        assert!(!cache.is_idle());
        for i in 0..10_000 {
            assert!(!cache.start(Path::new(&i.to_string())));
        }
        assert_eq!(cache.entries.len(), MAX_IN_FLIGHT);
        cache.finish(Path::new("a"), failed());
        assert!(cache.start(Path::new("now-visible")));
        assert!(!cache.start(Path::new("a")), "failed files do not loop");
    }

    #[test]
    fn eviction_preserves_active_requests_and_completion_stays_bounded() {
        let mut cache = Cache::default();
        let slow = Path::new("slow");
        cache.start(slow);
        for i in 0..CACHE_CAP * 3 {
            let path = PathBuf::from(i.to_string());
            assert!(cache.start(&path));
            cache.finish(&path, failed());
            assert!(cache.entries.len() <= CACHE_CAP);
            assert!(matches!(cache.get(slow), Some(ThumbnailState::Loading)));
            assert_eq!(cache.in_flight, 1);
        }
        cache.finish(slow, failed());
        cache.finish(slow, failed());
        cache.finish(Path::new("unknown"), failed());
        assert!(cache.is_idle());
    }

    #[test]
    fn decoder_failure_does_not_prevent_the_next_job() {
        assert!(decoder_result::<()>(|| panic!("injected codec panic")).is_err());
        assert_eq!(decoder_result(|| Ok(42)).unwrap(), 42);
    }

    #[test]
    fn corrupt_missing_and_oversized_files_fail_without_large_allocations() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("bad.png");
        assert!(decode_thumbnail(&path).is_err());
        std::fs::write(&path, b"invalid PNG").unwrap();
        assert!(decode_thumbnail(&path).is_err());
        std::fs::File::create(&path)
            .unwrap()
            .set_len(MAX_FILE_BYTES + 1)
            .unwrap();
        assert!(
            decode_thumbnail(&path)
                .unwrap_err()
                .to_string()
                .contains("size limit")
        );
        assert!(decode_thumbnail(dir.path()).is_err());
    }

    #[test]
    fn dimension_limit_rejects_a_valid_extremely_wide_image() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("wide.png");
        image::GrayImage::new(MAX_DIMENSION + 1, 1)
            .save(&path)
            .unwrap();
        assert!(decode_thumbnail(&path).is_err());
    }

    #[test]
    fn previews_keep_small_images_small_and_cap_large_ones() {
        let dir = tempfile::tempdir().unwrap();
        let small = dir.path().join("small.png");
        image::RgbaImage::from_pixel(40, 20, image::Rgba([10, 20, 30, 255]))
            .save(&small)
            .unwrap();
        let preview = decode_preview(&small).unwrap();
        let size = preview.size(0);
        assert_eq!((size.width.0, size.height.0), (40, 20));
        let wide = dir.path().join("wide.png");
        image::GrayImage::new(PREVIEW_EDGE * 2, 4)
            .save(&wide)
            .unwrap();
        let preview = decode_preview(&wide).unwrap();
        let size = preview.size(0);
        assert_eq!(size.width.0 as u32, PREVIEW_EDGE);
        assert!(size.height.0 >= 1);
    }

    #[test]
    fn normal_images_still_produce_bgra_thumbnails() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("small.png");
        image::RgbaImage::from_pixel(1, 1, image::Rgba([10, 20, 30, 255]))
            .save(&path)
            .unwrap();
        let thumbnail = decode_thumbnail(&path).unwrap();
        let bytes = thumbnail.as_bytes(0).unwrap();
        assert_eq!(bytes.len(), (THUMBNAIL_EDGE * THUMBNAIL_EDGE * 4) as usize);
        assert!(
            bytes
                .as_chunks::<4>()
                .0
                .iter()
                .all(|pixel| *pixel == [30, 20, 10, 255])
        );
    }
}
