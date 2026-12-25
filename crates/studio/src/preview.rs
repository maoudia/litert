//! What a code block in a reply can become: Mermaid drawn in place, and an
//! HTML page opened in the browser.

use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};

use gpui::{Image, ImageFormat};
use mermaid_rs_renderer as mermaid;

/// Drawings kept, so a frame does not lay every diagram out again.
const KEPT: usize = 64;

#[derive(Clone)]
pub struct Diagram {
    pub image: Arc<Image>,
    pub width: f32,
    pub height: f32,
}

fn draw(code: &str) -> Option<Diagram> {
    // The renderer is young: a panic on odd input must not take the app down.
    std::panic::catch_unwind(|| {
        let mut theme = mermaid::Theme::modern();
        theme.font_family = "Helvetica, Arial, sans-serif".into();
        let layout = mermaid::LayoutConfig::default();
        let parsed = mermaid::parse_mermaid_strict(code).ok()?;
        let laid = mermaid::compute_layout(&parsed.graph, &theme, &layout);
        let size = mermaid::measure_svg_dimensions(&laid, &layout, None);
        let svg = mermaid::render_svg(&laid, &theme, &layout);
        Some(Diagram {
            image: Arc::new(Image::from_bytes(ImageFormat::Svg, svg.into_bytes())),
            width: size.width,
            height: size.height,
        })
    })
    .ok()
    .flatten()
}

/// The drawing of a Mermaid source; `None` when it is not (yet) a diagram.
pub fn diagram(code: &str) -> Option<Diagram> {
    static DRAWN: Mutex<Option<HashMap<String, Option<Diagram>>>> = Mutex::new(None);
    let mut drawn = DRAWN.lock().unwrap_or_else(PoisonError::into_inner);
    let drawn = drawn.get_or_insert_default();
    if let Some(known) = drawn.get(code) {
        return known.clone();
    }
    if drawn.len() >= KEPT {
        drawn.clear();
    }
    let made = draw(code);
    drawn.insert(code.to_string(), made.clone());
    made
}

/// The page as it is saved: the model wrote it, so it may run its own
/// scripts and styles but load nothing from the network.
fn offline(html: &str) -> String {
    format!(
        "<!DOCTYPE html><meta charset=\"utf-8\"><meta http-equiv=\"Content-Security-Policy\" \
         content=\"default-src 'unsafe-inline' data:\">\n{html}"
    )
}

/// Write `html` where a browser can open it.
pub fn save_page(html: &str) -> Result<PathBuf, String> {
    let mut hash = DefaultHasher::new();
    html.hash(&mut hash);
    let file = std::env::temp_dir().join(format!("lmkit-preview-{:x}.html", hash.finish()));
    std::fs::write(&file, offline(html))
        .map_err(|e| format!("cannot write {}: {e}", file.display()))?;
    Ok(file)
}

#[cfg(test)]
mod tests {
    use super::*;

    // One test: the cache is shared, so filling it in another would empty it here.
    #[test]
    fn a_diagram_is_drawn_once_kept_until_full_and_nonsense_is_not() {
        let drawn = diagram("flowchart LR\n  A[Ask] --> B[Answer]").unwrap();
        assert!(drawn.width > 0. && drawn.height > 0.);
        diagram("graph LR; and-->this").unwrap();
        let again = diagram("flowchart LR\n  A[Ask] --> B[Answer]").unwrap();
        assert!(Arc::ptr_eq(&drawn.image, &again.image));
        assert!(diagram("flowchart LR\n  subgraph open\n  A --> B").is_none());
        for n in 0..=KEPT {
            diagram(&format!("flowchart LR\n  A{n} --> B"));
        }
        let redrawn = diagram("flowchart LR\n  A[Ask] --> B[Answer]").unwrap();
        assert!(!Arc::ptr_eq(&drawn.image, &redrawn.image));
    }

    #[test]
    fn a_saved_page_may_not_reach_the_network() {
        let page = format!("<h1>Hi {}</h1>", std::process::id());
        let file = save_page(&page).unwrap();
        let text = std::fs::read_to_string(file).unwrap();
        assert!(text.contains("default-src 'unsafe-inline' data:"));
        assert!(text.ends_with(&page));
    }

    #[test]
    fn a_page_that_cannot_be_written_says_so() {
        // Its own page: test runs side by side share the temp folder.
        let page = format!("<p>blocked {}</p>", std::process::id());
        let file = save_page(&page).unwrap();
        std::fs::remove_file(&file).unwrap();
        std::fs::create_dir(&file).unwrap();
        assert!(save_page(&page).unwrap_err().contains("cannot write"));
        std::fs::remove_dir(&file).unwrap();
    }
}
