//! Finding the next or previous photo in a photo's folder.

use std::cmp::Ordering;
use std::ffi::OsStr;
use std::io;
use std::iter::Peekable;
use std::path::{Path, PathBuf};
use std::str::Chars;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    Next,
    Previous,
}

/// Returns the photo after or before `current` in its folder, in Explorer's name order,
/// wrapping around at either end. Files that aren't supported images are skipped.
///
/// The folder is read on every call, so files added or removed since the last call are
/// taken into account. `current` itself need not exist anymore (it may have been deleted).
/// Returns `None` if the folder has no images other than `current`.
pub fn neighbor(current: &Path, direction: Direction) -> io::Result<Option<PathBuf>> {
    let folder = current.parent().unwrap_or(Path::new("."));
    let Some(current_name) = current.file_name() else {
        return Ok(None);
    };

    let mut names = image_names(folder)?;
    names.sort_by(|a, b| compare_names(a, b));

    // Where `current` is, or would be if it still existed.
    let (index, found) = match names.binary_search_by(|name| compare_names(name, current_name)) {
        Ok(i) => (i, true),
        Err(i) => (i, false),
    };
    let others = names.len() - usize::from(found);
    if others == 0 {
        return Ok(None);
    }

    let len = names.len();
    let target = match direction {
        Direction::Next if found => (index + 1) % len,
        Direction::Next => index % len,
        Direction::Previous => (index + len - 1) % len,
    };
    Ok(Some(folder.join(&names[target])))
}

/// Names of the visible files in `folder` that have a supported image extension.
fn image_names(folder: &Path) -> io::Result<Vec<std::ffi::OsString>> {
    let mut names = Vec::new();
    for entry in std::fs::read_dir(folder)? {
        let Ok(entry) = entry else { continue };
        let Ok(metadata) = entry.metadata() else {
            continue;
        };
        if metadata.is_file() && !is_hidden(&metadata) && is_supported_image(&entry.path()) {
            names.push(entry.file_name());
        }
    }
    Ok(names)
}

/// Whether the file's extension is an image format this build can decode.
fn is_supported_image(path: &Path) -> bool {
    path.extension()
        .and_then(image::ImageFormat::from_extension)
        .is_some_and(|format| format.reading_enabled())
}

#[cfg(windows)]
fn is_hidden(metadata: &std::fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    const FILE_ATTRIBUTE_HIDDEN: u32 = 0x2;
    metadata.file_attributes() & FILE_ATTRIBUTE_HIDDEN != 0
}

#[cfg(not(windows))]
fn is_hidden(_metadata: &std::fs::Metadata) -> bool {
    false
}

/// Orders file names like Explorer: ignoring case, and comparing runs of digits by
/// their numeric value, so "img2" comes before "img10".
fn compare_names(a: &OsStr, b: &OsStr) -> Ordering {
    let (a, b) = (a.to_string_lossy(), b.to_string_lossy());
    natural_cmp(&a, &b)
        // Names equal apart from case or leading zeros still need a consistent order.
        .then_with(|| a.cmp(&b))
}

fn natural_cmp(a: &str, b: &str) -> Ordering {
    let (mut a, mut b) = (a.chars().peekable(), b.chars().peekable());
    loop {
        let ordering = match (a.peek(), b.peek()) {
            (None, None) => return Ordering::Equal,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(x), Some(y)) if x.is_ascii_digit() && y.is_ascii_digit() => {
                compare_numbers(&take_digits(&mut a), &take_digits(&mut b))
            }
            (Some(&x), Some(&y)) => {
                a.next();
                b.next();
                x.to_lowercase().cmp(y.to_lowercase())
            }
        };
        if ordering != Ordering::Equal {
            return ordering;
        }
    }
}

fn take_digits(chars: &mut Peekable<Chars>) -> String {
    let mut digits = String::new();
    while let Some(&c) = chars.peek().filter(|c| c.is_ascii_digit()) {
        digits.push(c);
        chars.next();
    }
    digits
}

/// Compares two strings of ASCII digits by value, without overflowing on long runs.
fn compare_numbers(a: &str, b: &str) -> Ordering {
    let (a, b) = (a.trim_start_matches('0'), b.trim_start_matches('0'));
    a.len().cmp(&b.len()).then_with(|| a.cmp(b))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn natural_order() {
        let mut names = [
            "img10.jpg",
            "IMG2.jpg",
            "img1.jpg",
            "a.png",
            "img02.jpg",
            "B.png",
        ];
        names.sort_by(|a, b| compare_names(OsStr::new(a), OsStr::new(b)));
        assert_eq!(
            names,
            [
                "a.png",
                "B.png",
                "img1.jpg",
                // IMG2 and img02 have equal names; the exact-text tie-break puts uppercase first.
                "IMG2.jpg",
                "img02.jpg",
                "img10.jpg"
            ]
        );
    }

    /// A temporary folder containing the given files, removed when dropped.
    struct TempFolder(PathBuf);

    impl TempFolder {
        fn new(test_name: &str, files: &[&str]) -> Self {
            let path = std::env::temp_dir().join(format!(
                "photo_viewer_test_{test_name}_{}",
                std::process::id()
            ));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).unwrap();
            for file in files {
                fs::write(path.join(file), b"").unwrap();
            }
            Self(path)
        }

        fn neighbor(&self, current: &str, direction: Direction) -> Option<String> {
            neighbor(&self.0.join(current), direction)
                .unwrap()
                .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
        }
    }

    impl Drop for TempFolder {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn steps_through_images_and_wraps() {
        let folder = TempFolder::new(
            "wraps",
            &["a.jpg", "b.txt", "c.png", "d.webp", "notes.doc", "e.tiff"],
        );
        // e.tiff is skipped: TIFF support isn't compiled in.
        assert_eq!(
            folder.neighbor("a.jpg", Direction::Next).as_deref(),
            Some("c.png")
        );
        assert_eq!(
            folder.neighbor("c.png", Direction::Next).as_deref(),
            Some("d.webp")
        );
        assert_eq!(
            folder.neighbor("d.webp", Direction::Next).as_deref(),
            Some("a.jpg")
        );
        assert_eq!(
            folder.neighbor("a.jpg", Direction::Previous).as_deref(),
            Some("d.webp")
        );
        assert_eq!(
            folder.neighbor("c.png", Direction::Previous).as_deref(),
            Some("a.jpg")
        );
    }

    #[test]
    fn current_file_was_deleted() {
        let folder = TempFolder::new("deleted", &["a.jpg", "c.jpg", "e.jpg"]);
        assert_eq!(
            folder.neighbor("b.jpg", Direction::Next).as_deref(),
            Some("c.jpg")
        );
        assert_eq!(
            folder.neighbor("b.jpg", Direction::Previous).as_deref(),
            Some("a.jpg")
        );
        assert_eq!(
            folder.neighbor("z.jpg", Direction::Next).as_deref(),
            Some("a.jpg")
        );
        assert_eq!(
            folder.neighbor("z.jpg", Direction::Previous).as_deref(),
            Some("e.jpg")
        );
    }

    #[test]
    fn only_image_in_folder() {
        let folder = TempFolder::new("only", &["a.jpg", "readme.txt"]);
        assert_eq!(folder.neighbor("a.jpg", Direction::Next), None);
        assert_eq!(folder.neighbor("a.jpg", Direction::Previous), None);
    }
}
