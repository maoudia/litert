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

/// A Hugging Face model card reduced to what [`parse`] renders: no front
/// matter, HTML or images, links as their text, table rows as labelled bullets.
pub fn card(source: &str) -> String {
    let body = source
        .strip_prefix("---")
        .and_then(|rest| rest.split_once("\n---"))
        .map_or(source, |(_, body)| body);
    let (mut out, mut fenced) = (String::new(), false);
    // The column names of the table being read.
    let mut table: Option<Vec<String>> = None;
    for line in body.lines() {
        let fence = line.trim_start().starts_with("```");
        if !fenced && !fence && line.trim_start().starts_with('|') {
            let cells = cells(line);
            match &table {
                None => table = Some(cells),
                Some(names) if !is_rule(&cells) => out.push_str(&bullet_row(names, &cells)),
                Some(_) => {}
            }
            continue;
        }
        table = None;
        fenced ^= fence;
        if fence || fenced {
            out.push_str(line);
        } else {
            let text = plain(line);
            // A line that was only markup would leave a gap.
            if text.trim().is_empty() && !line.trim().is_empty() {
                continue;
            }
            out.push_str(&text);
        }
        out.push('\n');
    }
    out
}

fn cells(row: &str) -> Vec<String> {
    let inner = row.trim().trim_start_matches('|').trim_end_matches('|');
    inner
        .split('|')
        .map(|cell| plain(cell).replace("&nbsp;", " ").trim().to_string())
        .collect()
}

/// The `|:---|---:|` line under the column names.
fn is_rule(cells: &[String]) -> bool {
    cells
        .iter()
        .all(|c| c.chars().all(|c| matches!(c, '-' | ':')))
}

/// `- **first** · name: value · …`, readable at any width.
fn bullet_row(names: &[String], cells: &[String]) -> String {
    let mut parts = Vec::new();
    for (i, cell) in cells.iter().enumerate().filter(|(_, c)| !c.is_empty()) {
        let name = names.get(i).map_or("", String::as_str);
        parts.push(match i {
            0 => format!("**{cell}**"),
            _ if name.is_empty() => cell.clone(),
            _ => format!("{name}: {cell}"),
        });
    }
    format!("- {}\n", parts.join(" · "))
}

/// One line without HTML tags and images, with links replaced by their text.
fn plain(line: &str) -> String {
    let mut out = String::new();
    let mut rest = line;
    while let Some(at) = rest.find(['<', '[', '!']) {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let image = rest.starts_with("![");
        if let Some((text, after)) = link(rest.strip_prefix('!').unwrap_or(rest)) {
            if !image {
                out.push_str(&plain(text));
            }
            rest = after;
        } else if let Some(after) = after_tag(rest) {
            rest = after;
        } else {
            out.push_str(&rest[..1]);
            rest = &rest[1..];
        }
    }
    out + rest
}

#[cfg(test)]
mod link_parts {
    use super::link;

    #[test]
    fn a_link_needs_its_text_and_an_address_in_brackets_and_parens() {
        assert!(link("[a] b").is_none());
        assert!(link("[a](b").is_none());
        assert!(link("a").is_none());
        assert_eq!(link("[a](b) c").map(|(text, _)| text), Some("a"));
    }
}

/// `[text](url)` at the start: the text and what follows.
fn link(source: &str) -> Option<(&str, &str)> {
    let inner = source.strip_prefix('[')?;
    let mut depth = 0;
    let close = inner.find(|c| {
        match c {
            '[' => depth += 1,
            ']' if depth == 0 => return true,
            ']' => depth -= 1,
            _ => {}
        }
        false
    })?;
    let url = inner[close + 1..].strip_prefix('(')?;
    let end = url.find(')')?;
    Some((&inner[..close], &url[end + 1..]))
}

/// What follows the HTML tag or comment at the start; `a < b` is not one.
fn after_tag(source: &str) -> Option<&str> {
    let inner = source.strip_prefix('<')?;
    inner
        .starts_with(|c: char| c.is_ascii_alphabetic() || c == '/' || c == '!')
        .then(|| inner.split_once('>'))
        .flatten()
        .map(|(_, after)| after)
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
    fn a_model_card_loses_what_cannot_be_drawn() {
        let source = "---\nlicense: x\n---\n# T\n<p align=\"center\">\n![logo](a.png)\n\
            See [the [docs]](u) and <b>bold</b>, a < b > c, [1] !\n\
            ```\n<kept>\n| kept |\n```\n<i>end</i>";
        assert_eq!(
            card(source),
            "\n# T\nSee the [docs] and bold, a < b > c, [1] !\n```\n<kept>\n| kept |\n```\nend\n"
        );
        assert_eq!(card("--- not closed"), "--- not closed\n");
    }

    #[test]
    fn a_card_table_becomes_one_labelled_line_per_row() {
        let source = "| Device &nbsp; | [Back](u)end | |\n| :--- | ---: | - |\n\
            | Mac | GPU | 9 | more |\n| PC | | x |\ntext\n| A |\n|---|\n| b |";
        assert_eq!(
            card(source),
            "- **Mac** · Backend: GPU · 9 · more\n- **PC** · x\ntext\n- **b**\n"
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
