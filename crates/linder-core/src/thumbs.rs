// SPDX-License-Identifier: GPL-3.0-or-later
//! The freedesktop thumbnail cache (<https://specifications.freedesktop.org/thumbnail-spec/>).
//!
//! Thumbnails live in `$XDG_CACHE_HOME/thumbnails/<size>/<md5 of the file's URI>.png`, with the
//! original's URI, modification time and size stored in PNG text chunks. Using the shared cache
//! means previews other file managers already made are reused, and ours are reused by them.
//! Everything here is blocking I/O and runs on the blocking pool.

use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{BufReader, BufWriter};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

use crate::paths;
use crate::preview::PreviewImage;

/// The spec's "large" size class: thumbnails up to this many pixels on the longer side.
pub const LARGE_EDGE: u32 = 256;
const LARGE_DIR: &str = "large";

/// Largest thumbnail we are willing to read back (guards against a hostile cache file).
const MAX_CACHED_EDGE: u32 = 2048;

/// A thumbnail cache directory.
#[derive(Debug, Clone)]
pub struct ThumbCache {
    root: PathBuf,
}

impl ThumbCache {
    /// A cache rooted at `root` (normally `~/.cache/thumbnails`).
    pub fn new(root: PathBuf) -> Self {
        Self { root }
    }

    /// The user's shared thumbnail cache.
    pub fn system() -> Self {
        Self::new(paths::cache_home().join("thumbnails"))
    }

    /// Where the "large" thumbnail of `file` is (or would be) stored.
    pub fn path_for(&self, file: &Path) -> PathBuf {
        let digest = md5::compute(file_uri(file).as_bytes());
        self.root.join(LARGE_DIR).join(format!("{digest:x}.png"))
    }

    /// Reads the cached thumbnail of `file`, if there is one that still matches the file's
    /// modification time (seconds since the epoch) and size.
    pub fn load(&self, file: &Path, mtime: u64, size: u64) -> Option<PreviewImage> {
        let reader = BufReader::new(File::open(self.path_for(file)).ok()?);
        let mut decoder = png::Decoder::new(reader);
        decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
        let mut reader = decoder.read_info().ok()?;

        let text: HashMap<String, String> = reader
            .info()
            .uncompressed_latin1_text
            .iter()
            .map(|chunk| (chunk.keyword.clone(), chunk.text.clone()))
            .collect();
        if text.get("Thumb::URI")? != &file_uri(file) {
            return None;
        }
        if text.get("Thumb::MTime")?.trim().parse::<u64>().ok()? != mtime {
            return None;
        }
        if let Some(cached_size) = text.get("Thumb::Size")
            && cached_size.trim().parse::<u64>().ok()? != size
        {
            return None;
        }
        let source_size = match (
            text.get("Thumb::Image::Width")
                .and_then(|v| v.trim().parse().ok()),
            text.get("Thumb::Image::Height")
                .and_then(|v| v.trim().parse().ok()),
        ) {
            (Some(w), Some(h)) => Some((w, h)),
            _ => None,
        };

        let (width, height) = reader.info().size();
        if width == 0 || height == 0 || width > MAX_CACHED_EDGE || height > MAX_CACHED_EDGE {
            return None;
        }
        let mut buffer = vec![0; reader.output_buffer_size()?];
        let frame = reader.next_frame(&mut buffer).ok()?;
        let rgba = to_rgba(&buffer[..frame.buffer_size()], frame.color_type)?;
        Some(PreviewImage {
            width,
            height,
            rgba,
            source_size,
        })
    }

    /// Stores a thumbnail of `file`. The file is written under a temporary name and renamed, so
    /// other programs never see half a thumbnail. Directories are created private (0700) and the
    /// thumbnail is readable only by the user (0600), as the spec asks.
    pub fn store(
        &self,
        file: &Path,
        mtime: u64,
        size: u64,
        image: &PreviewImage,
    ) -> std::io::Result<()> {
        let target = self.path_for(file);
        let dir = target.parent().expect("a thumbnail path has a parent");
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)?;

        let temporary = dir.join(format!(
            ".{}.{}.tmp",
            target
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("thumb"),
            std::process::id()
        ));
        let result = (|| -> Result<(), Box<dyn std::error::Error>> {
            let handle = fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&temporary)?;
            let mut encoder = png::Encoder::new(BufWriter::new(handle), image.width, image.height);
            encoder.set_color(png::ColorType::Rgba);
            encoder.set_depth(png::BitDepth::Eight);
            encoder.add_text_chunk("Thumb::URI".into(), file_uri(file))?;
            encoder.add_text_chunk("Thumb::MTime".into(), mtime.to_string())?;
            encoder.add_text_chunk("Thumb::Size".into(), size.to_string())?;
            if let Some((w, h)) = image.source_size {
                encoder.add_text_chunk("Thumb::Image::Width".into(), w.to_string())?;
                encoder.add_text_chunk("Thumb::Image::Height".into(), h.to_string())?;
            }
            encoder.add_text_chunk("Software".into(), "Linder".into())?;
            let mut writer = encoder.write_header()?;
            writer.write_image_data(&image.rgba)?;
            writer.finish()?;
            Ok(())
        })();
        match result {
            Ok(()) => fs::rename(&temporary, &target),
            Err(e) => {
                let _ = fs::remove_file(&temporary);
                Err(std::io::Error::other(e.to_string()))
            }
        }
    }
}

/// Expands decoded PNG data of any 8-bit color type to RGBA.
fn to_rgba(data: &[u8], color: png::ColorType) -> Option<Vec<u8>> {
    use png::ColorType::{Grayscale, GrayscaleAlpha, Indexed, Rgb, Rgba};
    let out = match color {
        Rgba => data.to_vec(),
        Rgb => data
            .as_chunks::<3>()
            .0
            .iter()
            .flat_map(|p| [p[0], p[1], p[2], 255])
            .collect(),
        Grayscale => data.iter().flat_map(|&g| [g, g, g, 255]).collect(),
        GrayscaleAlpha => data
            .as_chunks::<2>()
            .0
            .iter()
            .flat_map(|p| [p[0], p[0], p[0], p[1]])
            .collect(),
        // `EXPAND` turns indexed images into RGB(A), so this does not happen.
        Indexed => return None,
    };
    Some(out)
}

/// The canonical `file://` URI of a path, escaped the way GLib's `g_filename_to_uri` does it,
/// because the thumbnail's name is the MD5 of exactly this string.
pub(crate) fn file_uri(path: &Path) -> String {
    let mut uri = String::from("file://");
    for &byte in path.as_os_str().as_bytes() {
        let keep = byte.is_ascii_alphanumeric()
            || matches!(byte, b'-' | b'_' | b'.' | b'~' | b'/')
            || matches!(
                byte,
                b'!' | b'$'
                    | b'&'
                    | b'\''
                    | b'('
                    | b')'
                    | b'*'
                    | b'+'
                    | b','
                    | b';'
                    | b'='
                    | b':'
                    | b'@'
            );
        if keep {
            uri.push(char::from(byte));
        } else {
            uri.push_str(&format!("%{byte:02X}"));
        }
    }
    uri
}

#[cfg(test)]
mod tests {
    use super::*;

    fn image(width: u32, height: u32, rgba: [u8; 4]) -> PreviewImage {
        PreviewImage {
            width,
            height,
            rgba: rgba.repeat((width * height) as usize),
            source_size: Some((4000, 3000)),
        }
    }

    #[test]
    fn uris_are_escaped_like_glib_does() {
        assert_eq!(file_uri(Path::new("/home/u/a.png")), "file:///home/u/a.png");
        assert_eq!(
            file_uri(Path::new("/home/u/my photo.png")),
            "file:///home/u/my%20photo.png"
        );
        assert_eq!(
            file_uri(Path::new("/tmp/é#?.png")),
            "file:///tmp/%C3%A9%23%3F.png"
        );
        assert_eq!(
            file_uri(Path::new("/tmp/a&b=c;d,e")),
            "file:///tmp/a&b=c;d,e"
        );
    }

    #[test]
    fn thumbnails_are_named_by_the_md5_of_the_uri() {
        // MD5 of "abc" is a well-known test vector; it checks the hash crate is wired up.
        assert_eq!(
            format!("{:x}", md5::compute(b"abc")),
            "900150983cd24fb0d6963f7d28e17f72"
        );
        let cache = ThumbCache::new(PathBuf::from("/cache"));
        let path = cache.path_for(Path::new("/a/b.png"));
        let digest = format!("{:x}", md5::compute(b"file:///a/b.png"));
        assert_eq!(path, PathBuf::from(format!("/cache/large/{digest}.png")));
    }

    #[test]
    fn a_stored_thumbnail_comes_back_when_the_file_is_unchanged() {
        let dir = tempfile::tempdir().unwrap();
        let cache = ThumbCache::new(dir.path().to_path_buf());
        let file = Path::new("/photos/cat.jpg");
        let thumb = image(4, 2, [10, 20, 30, 255]);
        cache.store(file, 1_700_000_000, 12345, &thumb).unwrap();

        let back = cache.load(file, 1_700_000_000, 12345).expect("cache hit");
        assert_eq!(back, thumb);
    }

    #[test]
    fn a_changed_file_invalidates_its_thumbnail() {
        let dir = tempfile::tempdir().unwrap();
        let cache = ThumbCache::new(dir.path().to_path_buf());
        let file = Path::new("/photos/cat.jpg");
        cache
            .store(file, 100, 5, &image(2, 2, [1, 2, 3, 255]))
            .unwrap();
        assert!(cache.load(file, 101, 5).is_none(), "different mtime");
        assert!(cache.load(file, 100, 6).is_none(), "different size");
        assert!(
            cache.load(Path::new("/photos/dog.jpg"), 100, 5).is_none(),
            "other file"
        );
        assert!(cache.load(file, 100, 5).is_some());
    }

    #[test]
    fn files_are_written_privately_without_leftovers() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let cache = ThumbCache::new(dir.path().join("thumbnails"));
        let file = Path::new("/x/y.png");
        cache
            .store(file, 1, 1, &image(1, 1, [0, 0, 0, 255]))
            .unwrap();
        let stored = cache.path_for(file);
        assert_eq!(
            fs::metadata(&stored).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert_eq!(
            fs::metadata(stored.parent().unwrap())
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o700
        );
        let names: Vec<_> = fs::read_dir(stored.parent().unwrap())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(names.len(), 1, "no temporary files remain: {names:?}");
    }

    #[test]
    fn garbage_in_the_cache_is_ignored() {
        let dir = tempfile::tempdir().unwrap();
        let cache = ThumbCache::new(dir.path().to_path_buf());
        let file = Path::new("/x/y.png");
        let path = cache.path_for(file);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, b"this is not a png").unwrap();
        assert!(cache.load(file, 1, 1).is_none());
    }
}
