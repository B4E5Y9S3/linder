// SPDX-License-Identifier: GPL-3.0-or-later
//! Previews of the selected file: facts about it ([`Metadata`]) and, for images, a small decoded
//! picture ([`PreviewImage`]).
//!
//! Previews are made by [`PreviewProvider`]s, so further file types (text, PDF, video) can be added
//! without touching the preview pane. Providers only ever read regular files, never FIFOs, sockets
//! or devices, and they refuse files that are too big, so selecting something odd cannot hang the
//! app or exhaust memory.

use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use futures::FutureExt;
use futures::future::LocalBoxFuture;
use image::{DynamicImage, ImageDecoder, ImageReader, Limits};

use crate::entry::{Entry, EntryKind};
use crate::location::Location;
use crate::pool::{BlockingPool, CancelToken, run_blocking};
use crate::telemetry::next_op_id;
use crate::thumbs::{LARGE_EDGE, ThumbCache};

/// Image files bigger than this are not previewed.
pub const MAX_FILE_BYTES: u64 = 64 * 1024 * 1024;
/// Images with more pixels than this are not previewed (decoding needs memory per pixel).
pub const MAX_PIXELS: u64 = 50_000_000;
/// Memory a single decode may allocate.
const MAX_ALLOC_BYTES: u64 = 256 * 1024 * 1024;
/// Longest side of an image the decoder will accept at all.
const MAX_SIDE: u32 = 16_384;

/// Content types the image provider decodes.
const IMAGE_TYPES: &[&str] = &[
    "image/png",
    "image/jpeg",
    "image/gif",
    "image/webp",
    "image/bmp",
    "image/x-ms-bmp",
];

/// Facts about a selected item, ready for the preview pane to lay out and translate.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Metadata {
    /// Name to show.
    pub name: String,
    /// What the item is.
    pub kind: EntryKind,
    /// MIME type, if known.
    pub content_type: Option<String>,
    /// Size in bytes (not for directories).
    pub size: Option<u64>,
    /// Last modification time.
    pub modified: Option<SystemTime>,
    /// Where it is, as text for people (a path; for the trash, the name inside it).
    pub location: String,
    /// For a symbolic link, where it points.
    pub link_target: Option<PathBuf>,
    /// Themed icon names for the item, most specific first.
    pub icon_names: Vec<String>,
}

impl Metadata {
    /// Collects the facts about `entry`.
    pub fn from_entry(entry: &Entry) -> Self {
        let location = match entry.location.local_path() {
            Some(path) => path.display().to_string(),
            None => entry.location.scheme_path().display().to_string(),
        };
        let link_target = match &entry.kind {
            EntryKind::Symlink(link) => link.target.clone(),
            _ => None,
        };
        let icon_names = match &entry.kind {
            EntryKind::Special => vec!["text-x-generic".to_owned()],
            _ => crate::mime::icon_names(entry.content_type.as_deref()),
        };
        Self {
            name: entry.display_name.clone(),
            kind: entry.kind.clone(),
            content_type: entry.content_type.clone(),
            size: entry.size,
            modified: entry.modified,
            location,
            link_target,
            icon_names,
        }
    }
}

/// A decoded picture: 8-bit RGBA, not premultiplied.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreviewImage {
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
    /// `width * height * 4` bytes.
    pub rgba: Vec<u8>,
    /// The size of the original image, when known.
    pub source_size: Option<(u32, u32)>,
}

/// Why a provider produced no picture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PreviewSkip {
    /// The file is too big (in bytes or pixels) to preview.
    TooLarge,
    /// The file could not be read or decoded, or the preview was cancelled.
    Failed,
}

/// What providers need from the app.
#[derive(Clone)]
pub struct PreviewContext {
    /// Where blocking work runs.
    pub pool: Rc<dyn BlockingPool>,
    /// The thumbnail cache.
    pub cache: Arc<ThumbCache>,
}

/// The result of loading a preview.
pub type PreviewFuture = LocalBoxFuture<'static, Result<PreviewImage, PreviewSkip>>;

/// Makes pictures for one family of files.
pub trait PreviewProvider {
    /// Whether this provider can preview `entry`.
    fn handles(&self, entry: &Entry) -> bool;

    /// Loads the preview. Dropping the future cancels the work.
    fn load(&self, entry: &Entry, context: &PreviewContext) -> PreviewFuture;
}

/// The set of providers, tried in order.
pub struct PreviewRegistry {
    providers: Vec<Box<dyn PreviewProvider>>,
}

impl PreviewRegistry {
    /// The providers Linder ships with.
    pub fn standard() -> Self {
        Self {
            providers: vec![Box::new(ImagePreview)],
        }
    }

    /// Starts loading a preview for `entry`, or `None` if no provider handles it.
    pub fn load(&self, entry: &Entry, context: &PreviewContext) -> Option<PreviewFuture> {
        self.providers
            .iter()
            .find(|provider| provider.handles(entry))
            .map(|provider| provider.load(entry, context))
    }
}

/// Previews PNG, JPEG, GIF (first frame), WebP and BMP images.
pub struct ImagePreview;

impl PreviewProvider for ImagePreview {
    fn handles(&self, entry: &Entry) -> bool {
        let is_file = match &entry.kind {
            EntryKind::File => true,
            EntryKind::Symlink(link) => !link.broken && !link.points_to_dir,
            EntryKind::Dir | EntryKind::Special => false,
        };
        let supported = entry
            .content_type
            .as_deref()
            .is_some_and(|t| IMAGE_TYPES.contains(&t));
        is_file && supported && entry.location.local_path().is_some()
    }

    fn load(&self, entry: &Entry, context: &PreviewContext) -> PreviewFuture {
        let Some(path) = entry.location.local_path().map(Path::to_path_buf) else {
            return async { Err(PreviewSkip::Failed) }.boxed_local();
        };
        let (pool, cache) = (context.pool.clone(), context.cache.clone());
        async move {
            let op = next_op_id();
            let started = std::time::Instant::now();
            tracing::info!(op, "preview started");
            let mut guard = LogIfCancelled {
                op,
                finished: false,
            };
            let outcome =
                run_blocking(pool.as_ref(), move |token| decode_job(&path, &cache, token))
                    .await
                    .unwrap_or(Err(PreviewSkip::Failed));
            guard.finished = true;
            tracing::info!(
                op,
                ok = outcome.is_ok(),
                skipped = ?outcome.as_ref().err(),
                elapsed_ms = started.elapsed().as_millis() as u64,
                "preview finished"
            );
            outcome
        }
        .boxed_local()
    }
}

/// Logs when a preview future is dropped before it finished (the selection moved on).
struct LogIfCancelled {
    op: u64,
    finished: bool,
}

impl Drop for LogIfCancelled {
    fn drop(&mut self) {
        if !self.finished {
            tracing::info!(op = self.op, "preview cancelled");
        }
    }
}

/// The blocking part: checks the file, consults the cache, decodes and downsizes.
fn decode_job(
    path: &Path,
    cache: &ThumbCache,
    token: &CancelToken,
) -> Result<PreviewImage, PreviewSkip> {
    // Never open anything but a regular file: opening a FIFO would block forever. `metadata`
    // follows symlinks, so a link to a FIFO is refused too.
    let metadata = std::fs::metadata(path).map_err(|_| PreviewSkip::Failed)?;
    if !metadata.is_file() {
        return Err(PreviewSkip::Failed);
    }
    if metadata.len() > MAX_FILE_BYTES {
        return Err(PreviewSkip::TooLarge);
    }
    let size = metadata.len();
    let mtime = metadata
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_secs());

    if let Some(hit) = cache.load(path, mtime, size) {
        tracing::debug!("preview came from the thumbnail cache");
        return Ok(hit);
    }
    if token.is_cancelled() {
        return Err(PreviewSkip::Failed);
    }

    let mut picture = decode(path, token)?;

    let source_size = (picture.width(), picture.height());
    let needs_thumbnail = picture.width().max(picture.height()) > LARGE_EDGE;
    if needs_thumbnail {
        picture = picture.thumbnail(LARGE_EDGE, LARGE_EDGE);
    }
    let rgba = picture.into_rgba8();
    let result = PreviewImage {
        width: rgba.width(),
        height: rgba.height(),
        rgba: rgba.into_raw(),
        source_size: Some(source_size),
    };
    // Small images are cheap to decode again, so only real thumbnails are written to the cache.
    if needs_thumbnail && let Err(error) = cache.store(path, mtime, size, &result) {
        tracing::debug!(%error, "could not write a thumbnail to the cache");
    }
    Ok(result)
}

/// Reads a whole picture within the limits, turned the way it was taken.
fn decode(path: &Path, token: &CancelToken) -> Result<DynamicImage, PreviewSkip> {
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_SIDE);
    limits.max_image_height = Some(MAX_SIDE);
    limits.max_alloc = Some(MAX_ALLOC_BYTES);
    let mut reader = ImageReader::open(path)
        .and_then(ImageReader::with_guessed_format)
        .map_err(|_| PreviewSkip::Failed)?;
    reader.limits(limits);
    let mut decoder = reader.into_decoder().map_err(skip_for)?;
    let (width, height) = decoder.dimensions();
    if u64::from(width) * u64::from(height) > MAX_PIXELS {
        return Err(PreviewSkip::TooLarge);
    }
    let orientation = decoder
        .orientation()
        .unwrap_or(image::metadata::Orientation::NoTransforms);
    let mut picture = DynamicImage::from_decoder(decoder).map_err(skip_for)?;
    picture.apply_orientation(orientation);
    if token.is_cancelled() {
        return Err(PreviewSkip::Failed);
    }
    Ok(picture)
}

/// The picture in a regular file at up to `edge` pixels on its longer side, for Quick Look.
/// Blocks; call it off the main loop.
pub fn full_image(path: &Path, edge: u32) -> Option<PreviewImage> {
    let metadata = std::fs::metadata(path).ok()?;
    if !metadata.is_file() || metadata.len() > MAX_FILE_BYTES {
        return None;
    }
    let mut picture = decode(path, &CancelToken::default()).ok()?;
    let source_size = (picture.width(), picture.height());
    if picture.width().max(picture.height()) > edge {
        picture = picture.thumbnail(edge, edge);
    }
    let rgba = picture.into_rgba8();
    Some(PreviewImage {
        width: rgba.width(),
        height: rgba.height(),
        rgba: rgba.into_raw(),
        source_size: Some(source_size),
    })
}

/// Decoder errors that mean "too big" versus everything else.
fn skip_for(error: image::ImageError) -> PreviewSkip {
    use image::error::{ImageError, LimitErrorKind};
    match error {
        ImageError::Limits(limit) => match limit.kind() {
            LimitErrorKind::DimensionError | LimitErrorKind::InsufficientMemory => {
                PreviewSkip::TooLarge
            }
            _ => PreviewSkip::Failed,
        },
        other => {
            tracing::debug!(%other, "an image could not be decoded");
            PreviewSkip::Failed
        }
    }
}

/// Convenience for callers that only have a location.
pub fn is_previewable_location(location: &Location) -> bool {
    location
        .local_path()
        .is_some_and(|path| !is_behind_gvfs(path))
}

/// Whether `path` is on a phone, camera or server reached through gvfs, where reading files
/// just to draw them would take long and changes are not reliably announced.
pub fn is_behind_gvfs(path: &Path) -> bool {
    let mut after_gvfs = false;
    path.components().any(|part| {
        let part = part.as_os_str().to_string_lossy();
        let device = after_gvfs
            && [
                "mtp:",
                "gphoto2:",
                "afc:",
                "smb-share:",
                "sftp:",
                "ftp:",
                "ftps:",
                "dav:",
                "nfs:",
            ]
            .iter()
            .any(|kind| part.starts_with(kind));
        after_gvfs = part == "gvfs";
        device
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pool::testing::ThreadPerJob;
    use image::{ImageFormat, Rgba, RgbaImage};

    #[test]
    fn nothing_is_decoded_unasked_from_a_phone() {
        for (path, decode) in [
            ("/run/user/1000/gvfs/mtp:host=Phone/DCIM/a.jpg", false),
            ("/run/user/1000/gvfs/gphoto2:host=Cam/a.jpg", false),
            ("/run/user/1000/gvfs/sftp:host=x/a.jpg", false),
            (
                "/run/user/1000/gvfs/smb-share:server=n,share=s/a.jpg",
                false,
            ),
            ("/home/u/mtp:notes/a.jpg", true),
        ] {
            assert_eq!(is_previewable_location(&Location::local(path)), decode);
        }
    }

    fn context(cache_dir: &Path) -> PreviewContext {
        PreviewContext {
            pool: Rc::new(ThreadPerJob),
            cache: Arc::new(ThumbCache::new(cache_dir.to_path_buf())),
        }
    }

    fn entry_for(path: &Path, content_type: &str) -> Entry {
        let mut entry = Entry::new(Location::local(path), EntryKind::File);
        entry.content_type = Some(content_type.to_owned());
        entry
    }

    fn write_image(path: &Path, width: u32, height: u32, color: [u8; 4], format: ImageFormat) {
        let picture = RgbaImage::from_pixel(width, height, Rgba(color));
        let picture = if format == ImageFormat::Jpeg {
            DynamicImage::ImageRgb8(DynamicImage::ImageRgba8(picture).into_rgb8())
        } else {
            DynamicImage::ImageRgba8(picture)
        };
        picture.save_with_format(path, format).unwrap();
    }

    fn load(entry: &Entry, ctx: &PreviewContext) -> Result<PreviewImage, PreviewSkip> {
        let future = PreviewRegistry::standard()
            .load(entry, ctx)
            .expect("an image provider handles this entry");
        futures::executor::block_on(future)
    }

    #[test]
    fn big_images_are_scaled_down_keeping_their_proportions() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("wide.png");
        write_image(&path, 1000, 500, [200, 10, 10, 255], ImageFormat::Png);
        let preview = load(
            &entry_for(&path, "image/png"),
            &context(&dir.path().join("cache")),
        )
        .unwrap();
        assert_eq!((preview.width, preview.height), (256, 128));
        assert_eq!(preview.rgba.len(), 256 * 128 * 4);
        assert_eq!(preview.source_size, Some((1000, 500)));
        assert!(
            preview.rgba[..4]
                .iter()
                .zip([200, 10, 10, 255])
                .all(|(a, b)| a.abs_diff(b) <= 2)
        );
    }

    #[test]
    fn small_images_are_not_enlarged_or_cached() {
        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path().join("cache");
        let path = dir.path().join("tiny.png");
        write_image(&path, 20, 10, [1, 2, 3, 255], ImageFormat::Png);
        let preview = load(&entry_for(&path, "image/png"), &context(&cache)).unwrap();
        assert_eq!((preview.width, preview.height), (20, 10));
        assert!(!cache.exists(), "nothing worth caching");
    }

    #[test]
    fn jpeg_gif_and_bmp_decode_too() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = context(&dir.path().join("cache"));
        for (name, format, mime) in [
            ("a.jpg", ImageFormat::Jpeg, "image/jpeg"),
            ("a.gif", ImageFormat::Gif, "image/gif"),
            ("a.bmp", ImageFormat::Bmp, "image/bmp"),
        ] {
            let path = dir.path().join(name);
            write_image(&path, 64, 32, [10, 200, 10, 255], format);
            let preview =
                load(&entry_for(&path, mime), &ctx).unwrap_or_else(|e| panic!("{name}: {e:?}"));
            assert_eq!((preview.width, preview.height), (64, 32), "{name}");
        }
    }

    #[test]
    fn thumbnails_are_written_to_the_shared_cache_and_read_back() {
        let dir = tempfile::tempdir().unwrap();
        let cache_dir = dir.path().join("cache");
        let path = dir.path().join("photo.png");
        write_image(&path, 800, 800, [0, 0, 255, 255], ImageFormat::Png);
        let ctx = context(&cache_dir);
        let entry = entry_for(&path, "image/png");
        let first = load(&entry, &ctx).unwrap();

        let cached = ctx.cache.path_for(&path);
        assert!(cached.exists(), "a thumbnail was written to {cached:?}");

        // Replace the cached picture with a different color: a read-through cache returns it
        // instead of decoding the original again.
        let metadata = std::fs::metadata(&path).unwrap();
        let mtime = metadata
            .modified()
            .unwrap()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs();
        let mut marked = first.clone();
        marked.rgba = [255, 0, 0, 255].repeat((marked.width * marked.height) as usize);
        ctx.cache
            .store(&path, mtime, metadata.len(), &marked)
            .unwrap();
        let second = load(&entry, &ctx).unwrap();
        assert_eq!(&second.rgba[..4], &[255, 0, 0, 255]);
    }

    #[test]
    fn a_modified_file_is_decoded_again() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = context(&dir.path().join("cache"));
        let path = dir.path().join("photo.png");
        write_image(&path, 600, 600, [0, 255, 0, 255], ImageFormat::Png);
        let entry = entry_for(&path, "image/png");
        load(&entry, &ctx).unwrap();

        // Same size class, different content and a later modification time.
        std::thread::sleep(std::time::Duration::from_millis(1100));
        write_image(&path, 600, 600, [255, 255, 0, 255], ImageFormat::Png);
        let again = load(&entry, &ctx).unwrap();
        assert!(again.rgba[0] > 200 && again.rgba[1] > 200 && again.rgba[2] < 50);
    }

    #[test]
    fn corrupt_files_are_skipped_not_fatal() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("broken.png");
        std::fs::write(&path, b"\x89PNG\r\n\x1a\nnot really").unwrap();
        let result = load(
            &entry_for(&path, "image/png"),
            &context(&dir.path().join("cache")),
        );
        assert_eq!(result, Err(PreviewSkip::Failed));
    }

    #[test]
    fn huge_dimensions_are_refused_before_decoding() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("tall.png");
        // 20,000 pixels wide is beyond what we decode, however few rows it has.
        write_image(&path, 20_000, 2, [0, 0, 0, 255], ImageFormat::Png);
        let result = load(
            &entry_for(&path, "image/png"),
            &context(&dir.path().join("cache")),
        );
        assert_eq!(result, Err(PreviewSkip::TooLarge));
    }

    #[test]
    fn only_image_types_and_plain_files_are_handled() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("x.png");
        let provider = ImagePreview;
        assert!(provider.handles(&entry_for(&path, "image/png")));
        assert!(!provider.handles(&entry_for(&path, "text/plain")));
        assert!(!provider.handles(&entry_for(&path, "image/svg+xml")));
        let mut special = entry_for(&path, "image/png");
        special.kind = EntryKind::Special;
        assert!(!provider.handles(&special));
        let mut folder = entry_for(&path, "image/png");
        folder.kind = EntryKind::Dir;
        assert!(!provider.handles(&folder));
        let mut no_type = entry_for(&path, "image/png");
        no_type.content_type = None;
        assert!(!provider.handles(&no_type));
    }

    #[test]
    fn a_fifo_pretending_to_be_an_image_never_blocks() {
        let dir = tempfile::tempdir().unwrap();
        let fifo = dir.path().join("pipe.png");
        let made = std::process::Command::new("mkfifo")
            .arg(&fifo)
            .status()
            .is_ok_and(|s| s.success());
        if !made {
            eprintln!("skipped: cannot create a FIFO here");
            return;
        }
        let entry = entry_for(&fifo, "image/png");
        let cache_dir = dir.path().join("cache");
        let (sender, receiver) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            // The context holds an `Rc`, so it is built on the thread that uses it.
            let _ = sender.send(load(&entry, &context(&cache_dir)));
        });
        let result = receiver
            .recv_timeout(std::time::Duration::from_secs(5))
            .expect("loading a FIFO must not block");
        assert_eq!(result, Err(PreviewSkip::Failed));
    }

    #[test]
    fn metadata_describes_the_entry() {
        let mut entry = entry_for(Path::new("/home/u/pics/cat.png"), "image/png");
        entry.size = Some(1234);
        let metadata = Metadata::from_entry(&entry);
        assert_eq!(metadata.name, "cat.png");
        assert_eq!(metadata.location, "/home/u/pics/cat.png");
        assert_eq!(metadata.size, Some(1234));
        assert_eq!(metadata.icon_names[0], "image-png");
        assert_eq!(metadata.link_target, None);
    }
}
