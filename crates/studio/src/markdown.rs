//! The markdown subset chat replies use, as plain blocks. UI-agnostic.

use std::ops::Range;

#[derive(Debug, PartialEq, Eq)]
pub enum Block {
    Heading(Inline),
    Paragraph(Inline),
    Bullet { marker: String, text: Inline },
    Code { language: String, code: String },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Style {
    Bold,
    Code,
}

/// Text with the markers removed and the byte ranges they styled.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Inline {
    pub text: String,
    pub spans: Vec<(Range<usize>, Style)>,
}

/// `**bold**` and `` `code` ``; an unmatched marker stays literal.
pub fn inline(source: &str) -> Inline {
    let mut out = Inline::default();
    let mut rest = source;
    loop {
        let next = [("**", Style::Bold), ("`", Style::Code)]
            .into_iter()
            .filter_map(|(mark, style)| {
                let open = rest.find(mark)?;
                let len = rest[open + mark.len()..].find(mark)?;
                (len > 0).then_some((open, len, mark.len(), style))
            })
            .min_by_key(|(open, ..)| *open);
        let Some((open, len, mark, style)) = next else {
            out.text.push_str(rest);
            return out;
        };
        out.text.push_str(&rest[..open]);
        let start = out.text.len();
        out.text.push_str(&rest[open + mark..open + mark + len]);
        out.spans.push((start..out.text.len(), style));
        rest = &rest[open + mark + len + mark..];
    }
}

fn bullet(line: &str) -> Option<(String, &str)> {
    let t = line.trim_start();
    if let Some(rest) = t.strip_prefix("- ").or_else(|| t.strip_prefix("* ")) {
        return Some(("•".into(), rest));
    }
    let (number, rest) = t.split_once(". ")?;
    (!number.is_empty() && number.bytes().all(|b| b.is_ascii_digit()))
        .then(|| (format!("{number}."), rest))
}

pub fn parse(source: &str) -> Vec<Block> {
    let mut blocks = Vec::new();
    let mut paragraph: Vec<&str> = Vec::new();
    let mut lines = source.lines();
    let flush = |paragraph: &mut Vec<&str>, blocks: &mut Vec<Block>| {
        if !paragraph.is_empty() {
            blocks.push(Block::Paragraph(inline(&paragraph.join("\n"))));
            paragraph.clear();
        }
    };
    while let Some(line) = lines.next() {
        if let Some(language) = line.trim_start().strip_prefix("```") {
            flush(&mut paragraph, &mut blocks);
            // A reply still streaming has no closing fence yet.
            let code: Vec<&str> = lines.by_ref().take_while(|l| l.trim() != "```").collect();
            blocks.push(Block::Code {
                language: language.trim().to_string(),
                code: code.join("\n"),
            });
        } else if line.trim().is_empty() {
            flush(&mut paragraph, &mut blocks);
        } else if line.starts_with('#') {
            flush(&mut paragraph, &mut blocks);
            blocks.push(Block::Heading(inline(line.trim_start_matches('#').trim())));
        } else if let Some((marker, text)) = bullet(line) {
            flush(&mut paragraph, &mut blocks);
            blocks.push(Block::Bullet {
                marker,
                text: inline(text),
            });
        } else {
            paragraph.push(line);
        }
    }
    flush(&mut paragraph, &mut blocks);
    blocks
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_markers_and_words_before_a_dot_stay_literal() {
        assert_eq!(inline("a `` b").text, "a `` b");
        assert!(inline("a `` b").spans.is_empty());
        assert_eq!(bullet("foo. bar"), None);
    }

    #[test]
    fn splits_blocks_and_keeps_code_verbatim() {
        let b = parse("# Title\n\nText\nmore\n\n- one\n2. two\n```rs\nlet a = **1**;\n\n```\nend");
        assert_eq!(b.len(), 6, "{b:?}");
        assert!(matches!(&b[1], Block::Paragraph(p) if p.text == "Text\nmore"));
        assert!(matches!(&b[3], Block::Bullet { marker, .. } if marker == "2."));
        assert_eq!(
            b[4],
            Block::Code {
                language: "rs".into(),
                code: "let a = **1**;\n".into()
            }
        );
    }

    #[test]
    fn inline_styles_and_unmatched_markers() {
        let i = inline("a **b** `c` **d");
        assert_eq!(i.text, "a b c **d");
        assert_eq!(i.spans, vec![(2..3, Style::Bold), (4..5, Style::Code)]);
        assert!(matches!(&parse("```\nopen")[0], Block::Code { code, .. } if code == "open"));
    }
}
