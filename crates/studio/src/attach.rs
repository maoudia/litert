//! Files sent with a message: images and audio as content parts, text files
//! inlined. Sessions keep the path, so the bytes are read at send time.

use std::path::{Path, PathBuf};

use base64::Engine;
use serde_json::{Value, json};

const MEDIA_LIMIT: u64 = 20 * 1024 * 1024;
const TEXT_LIMIT: u64 = 200 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Kind {
    Image,
    Audio,
    Text,
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Attachment {
    pub path: PathBuf,
    pub kind: Kind,
}

impl Attachment {
    pub fn new(path: PathBuf) -> Self {
        let kind = match extension(&path).as_str() {
            "png" | "jpg" | "jpeg" | "webp" | "gif" | "bmp" => Kind::Image,
            "wav" | "mp3" | "flac" | "ogg" => Kind::Audio,
            _ => Kind::Text,
        };
        Self { path, kind }
    }

    pub fn name(&self) -> String {
        self.path
            .file_name()
            .map_or_else(String::new, |n| n.to_string_lossy().into_owned())
    }

    /// The OpenAI content part for this file.
    pub fn part(&self) -> Result<Value, String> {
        let limit = match self.kind {
            Kind::Text => TEXT_LIMIT,
            _ => MEDIA_LIMIT,
        };
        let name = self.name();
        let size = std::fs::metadata(&self.path)
            .map_err(|e| format!("cannot read {name}: {e}"))?
            .len();
        if size > limit {
            return Err(format!("{name} is over {} KB", limit / 1024));
        }
        let bytes = std::fs::read(&self.path).map_err(|e| format!("cannot read {name}: {e}"))?;
        let encoded = || base64::engine::general_purpose::STANDARD.encode(&bytes);
        Ok(match self.kind {
            Kind::Image => {
                let subtype = match extension(&self.path).as_str() {
                    "jpg" => "jpeg".to_string(),
                    other => other.to_string(),
                };
                let url = format!("data:image/{subtype};base64,{}", encoded());
                json!({"type": "image_url", "image_url": {"url": url}})
            }
            Kind::Audio => {
                let format = extension(&self.path);
                json!({"type": "input_audio", "input_audio": {"data": encoded(), "format": format}})
            }
            Kind::Text => {
                let text = String::from_utf8(bytes)
                    .map_err(|_| format!("{name} is not a text, image or audio file"))?;
                json!({"type": "text", "text": format!("File {name}:\n```\n{text}\n```")})
            }
        })
    }
}

fn extension(path: &Path) -> String {
    path.extension()
        .map_or_else(String::new, |e| e.to_string_lossy().to_lowercase())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_size_limits_are_the_documented_ones() {
        assert_eq!((MEDIA_LIMIT, TEXT_LIMIT), (20_971_520, 204_800));
    }

    #[test]
    fn unreadable_oversized_and_binary_files_are_refused() {
        let dir = tempfile::tempdir().unwrap();
        let file = |name: &str, bytes: &[u8]| {
            let path = dir.path().join(name);
            std::fs::write(&path, bytes).unwrap();
            Attachment::new(path)
        };
        let part = |a: &Attachment| a.part().unwrap_err();
        assert!(
            part(&Attachment::new(dir.path().join("gone.txt"))).starts_with("cannot read gone.txt")
        );
        assert!(part(&Attachment::new(dir.path().to_path_buf())).starts_with("cannot read "));
        let at_limit = vec![b'a'; TEXT_LIMIT as usize];
        assert!(file("fits.txt", &at_limit).part().is_ok());
        let over = vec![b'a'; TEXT_LIMIT as usize + 1];
        assert_eq!(part(&file("big.txt", &over)), "big.txt is over 200 KB");
        assert_eq!(
            part(&file("blob.bin", &[0xff, 0xfe])),
            "blob.bin is not a text, image or audio file"
        );
        let jpg = file("a.JPG", b"x").part().unwrap();
        assert_eq!(jpg["image_url"]["url"], "data:image/jpeg;base64,eA==");
        let wav = file("a.wav", b"x").part().unwrap();
        assert_eq!(wav["input_audio"]["format"], "wav");
        assert_eq!(Attachment::new("/".into()).name(), "");
    }

    #[test]
    fn files_become_the_matching_content_part() {
        let dir = tempfile::tempdir().unwrap();
        let file = |name: &str, bytes: &[u8]| {
            let path = dir.path().join(name);
            std::fs::write(&path, bytes).unwrap();
            Attachment::new(path)
        };
        let image = file("a.JPG", b"abc").part().unwrap();
        assert_eq!(image["image_url"]["url"], "data:image/jpeg;base64,YWJj");
        let audio = file("v.wav", b"abc").part().unwrap();
        assert_eq!(audio["input_audio"]["data"], "YWJj");
        let text = file("n.md", b"hi").part().unwrap();
        assert_eq!(text["text"], "File n.md:\n```\nhi\n```");
        assert!(file("b.bin", &[0xff, 0xfe]).part().is_err());
        assert!(file("big.txt", &vec![b'a'; 300 * 1024]).part().is_err());
    }
}
