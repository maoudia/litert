//! Web search and page reading for the model's tools. Search goes to
//! DuckDuckGo's HTML page, or to a SearXNG server when one is set.

use std::time::Duration;

/// The longest page text handed to the model.
pub const PAGE_CHARS: usize = 6000;

const DUCKDUCKGO: &str = "https://html.duckduckgo.com/html/";

#[derive(Debug, PartialEq, Eq)]
pub struct Hit {
    pub title: String,
    pub url: String,
    pub snippet: String,
}

fn request(url: &str) -> Result<ureq::http::Response<ureq::Body>, String> {
    let agent = ureq::Agent::new_with_config(
        ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(20)))
            .build(),
    );
    agent
        .get(url)
        .header("User-Agent", "Mozilla/5.0 (compatible; lmkit-studio)")
        .call()
        .map_err(|e| e.to_string())
}

fn get(url: &str) -> Result<String, String> {
    request(url)?
        .body_mut()
        .with_config()
        .limit(2 * 1024 * 1024)
        .read_to_string()
        .map_err(|e| e.to_string())
}

/// Where DuckDuckGo keeps the icons of the sites it lists.
pub const ICONS: &str = "https://icons.duckduckgo.com/ip3/";

/// A site's icon. `None` when there is none, or `host` is not a plain name.
pub fn favicon(base: &str, host: &str) -> Option<(gpui::ImageFormat, Vec<u8>)> {
    let plain = host
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-');
    if host.is_empty() || !plain {
        return None;
    }
    let bytes = request(&format!("{base}{host}.ico"))
        .ok()?
        .body_mut()
        .with_config()
        .limit(256 * 1024)
        .read_to_vec()
        .ok()?;
    let format = if bytes.starts_with(b"\x89PNG") {
        gpui::ImageFormat::Png
    } else if bytes.starts_with(&[0, 0, 1, 0]) {
        gpui::ImageFormat::Ico
    } else {
        return None;
    };
    Some((format, bytes))
}

/// Percent-encode a query or parameter value.
pub fn encode(text: &str) -> String {
    text.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                char::from(b).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
}

fn decode(text: &str) -> String {
    let mut out = Vec::new();
    let mut bytes = text.bytes();
    while let Some(b) = bytes.next() {
        if b != b'%' {
            out.push(b);
            continue;
        }
        let pair: Vec<u8> = bytes.by_ref().take(2).collect();
        match std::str::from_utf8(&pair)
            .ok()
            .and_then(|hex| u8::from_str_radix(hex, 16).ok())
        {
            Some(byte) => out.push(byte),
            None => {
                out.push(b'%');
                out.extend(pair);
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// The words of an HTML page: no tags, scripts or styles, one blank-free line
/// per block.
pub fn text_of(html: &str) -> String {
    let mut out = String::new();
    let mut rest = html;
    while let Some(at) = rest.find('<') {
        out.push_str(&rest[..at]);
        rest = &rest[at + 1..];
        let name: String = rest
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == '/')
            .collect::<String>()
            .to_ascii_lowercase();
        let end = if name == "script" || name == "style" {
            // Skip the whole element.
            let close = format!("</{name}");
            let lower = rest.to_ascii_lowercase();
            lower
                .find(&close)
                .and_then(|from| lower[from..].find('>').map(|to| from + to))
        } else {
            rest.find('>')
        };
        let block = [
            "p", "br", "div", "li", "tr", "h1", "h2", "h3", "h4", "/p", "/div", "/h1", "/h2",
        ];
        if block.contains(&name.as_str()) {
            out.push('\n');
        }
        rest = end.map_or("", |end| &rest[end + 1..]);
    }
    out.push_str(rest);
    let plain = out
        .replace("&nbsp;", " ")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#x27;", "'")
        .replace("&#39;", "'")
        .replace("&amp;", "&");
    plain
        .lines()
        .map(|line| line.split_whitespace().collect::<Vec<_>>().join(" "))
        .filter(|line| !line.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

/// The results of a DuckDuckGo HTML page.
fn duckduckgo_hits(html: &str) -> Vec<Hit> {
    html.split("class=\"result__a\"")
        .skip(1)
        .filter_map(|block| {
            let (_, after) = block.split_once("href=\"")?;
            let (link, after) = after.split_once('"')?;
            let (_, after) = after.split_once('>')?;
            let (title, after) = after.split_once("</a>")?;
            // Results go through a redirect carrying the real address.
            let url = match link.split_once("uddg=") {
                Some((_, real)) => decode(real.split('&').next().unwrap_or(real)),
                None => link.to_string(),
            };
            let snippet = after
                .split_once("class=\"result__snippet\"")
                .and_then(|(_, s)| s.split_once('>'))
                .and_then(|(_, s)| s.split_once("</a>"))
                .map_or_else(String::new, |(s, _)| text_of(s));
            Some(Hit {
                title: text_of(title),
                url,
                snippet,
            })
        })
        .collect()
}

fn searxng_hits(body: &str) -> Vec<Hit> {
    let value: serde_json::Value = serde_json::from_str(body).unwrap_or_default();
    value["results"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|hit| {
            let text = |key: &str| hit[key].as_str().unwrap_or_default().to_string();
            Hit {
                title: text("title"),
                url: text("url"),
                snippet: text("content"),
            }
        })
        .collect()
}

/// The first few results for `query`, as text for the model. `searxng` is the
/// base address of a SearXNG server, or empty for DuckDuckGo.
pub fn search(searxng: &str, query: &str) -> Result<String, String> {
    search_at(DUCKDUCKGO, searxng, query)
}

fn search_at(duckduckgo: &str, searxng: &str, query: &str) -> Result<String, String> {
    let hits = if searxng.trim().is_empty() {
        duckduckgo_hits(&get(&format!("{duckduckgo}?q={}", encode(query)))?)
    } else {
        let base = searxng.trim().trim_end_matches('/');
        searxng_hits(&get(&format!(
            "{base}/search?format=json&q={}",
            encode(query)
        ))?)
    };
    if hits.is_empty() {
        return Err("no results (the search engine may be refusing automated requests)".into());
    }
    Ok(hits
        .iter()
        .take(8)
        .map(|h| format!("{}\n{}\n{}", h.title, h.url, h.snippet))
        .collect::<Vec<_>>()
        .join("\n\n"))
}

/// The readable text of a web page.
pub fn fetch(url: &str) -> Result<String, String> {
    Ok(text_of(&get(&address(url)?)?)
        .chars()
        .take(PAGE_CHARS)
        .collect())
}

/// `url` as a web address; a bare `www.example.com` means https.
fn address(url: &str) -> Result<String, String> {
    let url = url.trim();
    if url.starts_with("http://") || url.starts_with("https://") {
        Ok(url.to_string())
    } else if url.contains("://") {
        Err("only http and https addresses can be opened".into())
    } else {
        Ok(format!("https://{url}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_bare_address_means_https() {
        assert_eq!(address(" www.a.com/x ").unwrap(), "https://www.a.com/x");
        assert_eq!(address("http://a.com").unwrap(), "http://a.com");
        assert!(address("file:///etc/passwd").is_err());
    }

    #[test]
    fn pages_become_plain_text() {
        let html = "<head><style>a{}</style></head><h1>Title</h1><SCRIPT>x<y</SCRIPT>\
                    <p>One &amp;   two</p><br>three <b>&lt;4&gt;</b><unclosed";
        assert_eq!(text_of(html), "Title\nOne & two\nthree <4>");
        assert_eq!(text_of("a<script>never closed"), "a");
    }

    #[test]
    fn addresses_are_encoded_and_decoded() {
        assert_eq!(encode("a b&é"), "a%20b%26%C3%A9");
        assert_eq!(decode("a%20b%26%C3%A9"), "a b&é");
        assert_eq!(decode("100%zz %"), "100%zz %");
    }

    #[test]
    fn results_are_read_from_both_engines() {
        let page = concat!(
            r#"<a class="result__a" href="//duckduckgo.com/l/?uddg=https%3A%2F%2Frust%2Dlang.org%2F&amp;rut=1">The <b>Rust</b> language</a>"#,
            r#"<a class="result__snippet" href="x">Fast &amp; safe.</a>"#,
            r#"<a class="result__a" href="https://plain.example/">Plain</a>"#,
            r#"<a class="result__a">no link</a>"#,
        );
        let hit = |title: &str, url: &str, snippet: &str| Hit {
            title: title.into(),
            url: url.into(),
            snippet: snippet.into(),
        };
        assert_eq!(
            duckduckgo_hits(page),
            [
                hit(
                    "The Rust language",
                    "https://rust-lang.org/",
                    "Fast & safe."
                ),
                hit("Plain", "https://plain.example/", ""),
            ]
        );
        assert_eq!(
            searxng_hits(r#"{"results":[{"title":"T","url":"u","content":"c"},{}]}"#),
            [hit("T", "u", "c"), hit("", "", "")]
        );
        assert!(searxng_hits("not json").is_empty());
    }

    #[test]
    fn a_search_and_a_page_are_fetched() {
        let serve = |body: &'static str| {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let url = format!("http://{}", listener.local_addr().unwrap());
            std::thread::spawn(move || {
                use std::io::{Read, Write};
                for mut stream in listener.incoming().flatten() {
                    let _ = stream.read(&mut [0; 4096]);
                    let _ = write!(
                        stream,
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                }
            });
            url
        };
        let engine = serve(r#"{"results":[{"title":"T","url":"u","content":"c"}]}"#);
        assert_eq!(search(&format!("{engine}/ "), "q").unwrap(), "T\nu\nc");
        let empty = serve(r#"{"results":[]}"#);
        assert!(search(&empty, "q").unwrap_err().contains("no results"));
        assert_eq!(fetch(&serve("<p>page</p>")).unwrap(), "page");
        assert!(
            fetch("file:///etc/passwd")
                .unwrap_err()
                .contains("only http")
        );
        assert!(fetch("http://127.0.0.1:1/").is_err());
    }

    #[test]
    fn without_a_server_of_its_own_duckduckgo_is_asked() {
        assert!(search_at("http://127.0.0.1:1/", "", "q").is_err());
    }

    #[test]
    fn a_site_icon_is_kept_only_when_it_is_a_picture() {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}/", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            let huge = vec![0; 300 * 1024];
            let mut large = b"\x89PNG".to_vec();
            large.resize(200 * 1024, 0);
            let bodies: [&[u8]; 4] = [&large, &[0, 0, 1, 0, 9], b"<html>", &huge];
            for (mut stream, body) in listener.incoming().flatten().zip(bodies) {
                let _ = stream.read(&mut [0; 4096]);
                let _ = write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = stream.write_all(body);
            }
        });
        let format = |host| favicon(&base, host).map(|(format, _)| format);
        // Never asked: these are not names of sites.
        for host in ["", "a/b", "user@host", "host:80"] {
            assert_eq!(format(host), None, "{host}");
        }
        assert_eq!(format("a.example"), Some(gpui::ImageFormat::Png));
        assert_eq!(format("b.example"), Some(gpui::ImageFormat::Ico));
        assert_eq!(format("c.example"), None);
        // Too much to be an icon.
        assert_eq!(format("d.example"), None);
        assert_eq!(favicon("http://127.0.0.1:1/", "a.example"), None);
    }

    #[test]
    fn a_page_that_is_not_text_is_refused() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            use std::io::{Read, Write};
            for mut stream in listener.incoming().flatten() {
                let _ = stream.read(&mut [0; 4096]);
                let head = "HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n";
                let _ = stream.write_all(head.as_bytes());
                let _ = stream.write_all(&[0xff, 0xfe]);
            }
        });
        assert!(fetch(&url).is_err());
    }

    #[test]
    fn a_large_page_is_read_whole() {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let _ = stream.read(&mut [0; 4096]);
            let head = "HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n";
            let _ = stream.write_all(head.as_bytes());
            let _ = stream.write_all(&vec![b'a'; 1_500_000]);
        });
        assert_eq!(get(&url).unwrap().len(), 1_500_000);
    }
}
