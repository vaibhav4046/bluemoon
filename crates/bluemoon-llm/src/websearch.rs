//! Keyless web search for research and fact-checking.
//!
//! Plain HTTPS GETs to the HTML front ends of Bing and DuckDuckGo, then small
//! hand-rolled parsers (no scraping dependency, no API key). The parsers are
//! pure and tested against canned pages; the network path is exercised by
//! `bluemoon search` when a person runs it.

use std::time::Duration;

use base64::Engine;

/// Bing's HTML search endpoint.
pub const BING_URL: &str = "https://www.bing.com/search";
/// DuckDuckGo's HTML endpoint, used when Bing yields nothing.
pub const DDG_URL: &str = "https://html.duckduckgo.com/html/";

const USER_AGENT: &str =
    "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) \
     Chrome/124.0 Safari/537.36 Blue Moon/0.1 (+https://github.com/vaibhav4046/bluemoon)";

/// One web result.
#[derive(Debug, Clone, PartialEq)]
pub struct SearchHit {
    pub title: String,
    pub url: String,
    pub snippet: String,
}

impl SearchHit {
    /// One compact line for the model's feedback channel.
    pub fn to_line(&self) -> String {
        let snippet = truncate(&self.snippet, 220);
        if snippet.is_empty() {
            format!("- {} | {}", self.title, self.url)
        } else {
            format!("- {} | {} | {}", self.title, self.url, snippet)
        }
    }
}

/// The Bing request URL for a query.
pub fn bing_search_url(query: &str) -> String {
    format!("{BING_URL}?q={}", percent_encode(query.trim()))
}

/// The DuckDuckGo request URL for a query.
pub fn ddg_search_url(query: &str) -> String {
    format!("{DDG_URL}?q={}", percent_encode(query.trim()))
}

/// Search the web (Bing first, then DuckDuckGo) and return up to `limit` hits.
pub async fn search(query: &str, limit: usize) -> Result<Vec<SearchHit>, String> {
    if query.trim().is_empty() {
        return Err("empty search query".into());
    }
    let client = reqwest::Client::builder()
        .user_agent(USER_AGENT)
        .timeout(Duration::from_secs(15))
        .build()
        .map_err(|e| format!("http client: {e}"))?;

    let first_error = match fetch(&client, &bing_search_url(query)).await {
        Ok(html) => {
            let hits = parse_bing(&html, limit);
            if !hits.is_empty() {
                return Ok(hits);
            }
            "Bing returned no parsable results".to_string()
        }
        Err(e) => format!("Bing: {e}"),
    };

    match fetch(&client, &ddg_search_url(query)).await {
        Ok(html) => {
            let hits = parse_results(&html, limit);
            if !hits.is_empty() {
                return Ok(hits);
            }
            Err(format!(
                "{first_error}; DuckDuckGo returned no parsable results (bot check?)"
            ))
        }
        Err(e) => Err(format!("{first_error}; DuckDuckGo: {e}")),
    }
}

async fn fetch(client: &reqwest::Client, url: &str) -> Result<String, String> {
    let response = client
        .get(url)
        .send()
        .await
        .map_err(|e| format!("request failed: {e}"))?;
    let status = response.status();
    let text = response
        .text()
        .await
        .map_err(|e| format!("response: {e}"))?;
    if !status.is_success() {
        return Err(format!("HTTP {status}"));
    }
    Ok(text)
}

/// Extract results from Bing's HTML page.
pub fn parse_bing(html: &str, limit: usize) -> Vec<SearchHit> {
    let mut hits = Vec::new();
    let mut cursor = 0;
    while hits.len() < limit {
        let Some(rel) = html[cursor..].find("<li class=\"b_algo\"") else {
            break;
        };
        let start = cursor + rel;
        let end = html[start..]
            .find("</li>")
            .map(|e| start + e)
            .unwrap_or(html.len());
        let block = &html[start..end];
        cursor = (end + 5).min(html.len());
        let Some((title, href)) = first_heading_anchor(block) else {
            continue;
        };
        let Some(url) = bing_url(&href) else {
            continue;
        };
        if title.is_empty() {
            continue;
        }
        hits.push(SearchHit {
            title,
            url,
            snippet: first_paragraph(block),
        });
    }
    hits
}

/// The first `<h2><a href=...>title</a>` inside a Bing result block.
fn first_heading_anchor(block: &str) -> Option<(String, String)> {
    let h2 = block.find("<h2")?;
    let tag_start = block[h2..].find("<a")? + h2;
    let tag_end = block[tag_start..].find('>')? + tag_start;
    let href = attr(&block[tag_start..=tag_end], "href")?.to_string();
    let title_end = block[tag_end..].find("</a>")? + tag_end;
    Some((text_of(&block[tag_end + 1..title_end]), href))
}

/// The first paragraph of a Bing result block, cut before nested links.
fn first_paragraph(block: &str) -> String {
    let Some(p) = block.find("<p") else {
        return String::new();
    };
    let Some(tag_end) = block[p..].find('>').map(|e| p + e) else {
        return String::new();
    };
    let end = block[tag_end..]
        .find("</p>")
        .map(|e| tag_end + e)
        .unwrap_or(block.len());
    let mut inner = &block[tag_end + 1..end];
    if let Some(a) = inner.find("<a") {
        inner = &inner[..a];
    }
    text_of(inner)
}

/// Turn a Bing click-tracking link into the destination URL.
fn bing_url(href: &str) -> Option<String> {
    let decoded = decode_entities(href.trim());
    if let Some(rest) = decoded.split("u=a1").nth(1) {
        let encoded = rest.split('&').next().unwrap_or(rest);
        if let Some(url) = base64_url_decode(encoded) {
            if url.starts_with("http://") || url.starts_with("https://") {
                return Some(url);
            }
        }
    }
    if (decoded.starts_with("http://") || decoded.starts_with("https://"))
        && !decoded.contains("bing.com/ck/a")
    {
        return Some(decoded);
    }
    None
}

fn base64_url_decode(input: &str) -> Option<String> {
    let padded = input.trim_end_matches('=');
    let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(padded)
        .ok()?;
    String::from_utf8(bytes).ok()
}

/// Extract result title/url/snippet triplets from DuckDuckGo's HTML page.
pub fn parse_results(html: &str, limit: usize) -> Vec<SearchHit> {
    let mut hits = Vec::new();
    let mut cursor = 0;
    while hits.len() < limit {
        let Some(rel) = html[cursor..].find("result__a") else {
            break;
        };
        let marker = cursor + rel;
        let Some(tag_start) = html[..marker].rfind("<a") else {
            cursor = marker + 1;
            continue;
        };
        let Some(tag_end_rel) = html[marker..].find('>') else {
            break;
        };
        let tag_end = marker + tag_end_rel;
        let tag = &html[tag_start..=tag_end];
        let href = attr(tag, "href").unwrap_or("");
        let title_end = html[tag_end..]
            .find("</a>")
            .map(|e| tag_end + e)
            .unwrap_or(html.len());
        let title = text_of(&html[tag_end + 1..title_end]);
        cursor = (title_end + 4).min(html.len());
        let Some(url) = real_url(href) else {
            continue;
        };
        if title.is_empty() {
            continue;
        }
        let snippet = match html[cursor..].find("result__snippet") {
            Some(rel) => {
                let m = cursor + rel;
                let end = html[m..]
                    .find("</a>")
                    .or_else(|| html[m..].find("</div>"))
                    .map(|e| m + e)
                    .unwrap_or(html.len());
                let start = html[..m].rfind('>').map(|p| p + 1).unwrap_or(m);
                text_of(&html[start..end])
            }
            None => String::new(),
        };
        hits.push(SearchHit {
            title,
            url,
            snippet,
        });
    }
    hits
}

fn truncate(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    let cut: String = s.chars().take(max.saturating_sub(1)).collect();
    format!("{}…", cut.trim_end())
}

/// The value of `name` in one HTML tag, quoted or bare.
fn attr<'a>(tag: &'a str, name: &str) -> Option<&'a str> {
    let mut from = 0;
    while let Some(pos) = tag[from..].find(name) {
        let at = from + pos;
        let boundary = at == 0 || !tag.as_bytes()[at - 1].is_ascii_alphanumeric();
        let after = tag[at + name.len()..].trim_start();
        if boundary {
            if let Some(rest) = after.strip_prefix('=') {
                let rest = rest.trim_start();
                let quote = rest.chars().next()?;
                if quote == '"' || quote == '\'' {
                    if let Some(end) = rest[1..].find(quote) {
                        return Some(&rest[1..1 + end]);
                    }
                } else {
                    let end = rest
                        .find(|c: char| c.is_whitespace() || c == '>')
                        .unwrap_or(rest.len());
                    return Some(&rest[..end]);
                }
            }
        }
        from = at + name.len();
    }
    None
}

/// Turn a DuckDuckGo redirect link into the destination URL.
fn real_url(href: &str) -> Option<String> {
    let decoded = decode_entities(href.trim());
    if let Some(rest) = decoded.split("uddg=").nth(1) {
        let encoded = rest.split('&').next().unwrap_or(rest);
        let url = percent_decode(encoded);
        if url.starts_with("http://") || url.starts_with("https://") {
            return Some(url);
        }
    }
    if decoded.starts_with("http://") || decoded.starts_with("https://") {
        // Direct links to DuckDuckGo itself are ads or internal pages, not results.
        if decoded.to_ascii_lowercase().contains("//duckduckgo.com/") {
            return None;
        }
        return Some(decoded);
    }
    None
}

/// Visible text of an HTML fragment, entities decoded and whitespace folded.
fn text_of(html: &str) -> String {
    let mut out = String::with_capacity(html.len());
    let mut in_tag = false;
    for c in html.chars() {
        match c {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => out.push(c),
            _ => {}
        }
    }
    decode_entities(&out)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn decode_entities(s: &str) -> String {
    s.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#x27;", "'")
        .replace("&#39;", "'")
        .replace("&hellip;", "...")
        .replace("&nbsp;", " ")
        .replace("&amp;", "&")
}

fn percent_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len() * 3);
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                out.push(b as char)
            }
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'%' if i + 2 < bytes.len() => {
                let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).unwrap_or("");
                if let Ok(v) = u8::from_str_radix(hex, 16) {
                    out.push(v);
                    i += 3;
                } else {
                    out.push(b'%');
                    i += 1;
                }
            }
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    // A real Bing result block shape: click-tracking href with the destination
    // base64url-encoded after "u=a1" (this one is https://rust-lang.org/).
    const BING: &str = r##"
<li class="b_algo" data-id iid=SERP.1><link rel="stylesheet" href="https://r.bing.com/rp/x.css"/>
<h2><a target="_blank" href="https://www.bing.com/ck/a?!&amp;&amp;p=0ed8&amp;ptn=3&amp;u=a1aHR0cHM6Ly9ydXN0LWxhbmcub3JnLw&amp;ntb=1" h="ID=SERP,1.2"><strong>Rust Programming Language</strong></a></h2>
<div class="b_caption"><p class="b_lineclamp2">Rust is fast and memory-efficient.<a class="b_algoReadMore" href="https://www.bing.com/ck/a?!&amp;&amp;p=0ed8">Read more</a></p></div></li>
<li class="b_algo" data-id iid=SERP.2>
<h2><a href="https://doc.rust-lang.org/book/">The Rust Book</a></h2>
<div class="b_caption"><p>The official book, free online.</p></div></li>
"##;

    const DDG: &str = r##"
<div class="result results_links results_links_deep web-result">
  <div class="links_main links_deep result__body">
    <h2 class="result__title">
      <a rel="nofollow" class="result__a" href="//duckduckgo.com/l/?uddg=https%3A%2F%2Fwww.rust-lang.org%2F&amp;rut=abc">Rust Programming &amp; Language</a>
    </h2>
    <a class="result__snippet" href="//duckduckgo.com/l/?uddg=https%3A%2F%2Fwww.rust-lang.org%2F">A language empowering everyone to build <b>reliable</b> and efficient software.</a>
  </div>
</div>
<div class="result result--ad">
  <a class="result__a" href="https://duckduckgo.com/y.js?ad_provider=bing">An ad, not a result</a>
</div>
<div class="result results_links results_links_deep web-result">
  <h2 class="result__title">
    <a rel="nofollow" class="result__a" href="//duckduckgo.com/l/?uddg=https%3A%2F%2Fdoc.rust-lang.org%2Fbook%2F&amp;rut=def">The Rust Book</a>
  </h2>
  <a class="result__snippet" href="#">The official book, free online.</a>
</div>
"##;

    #[test]
    fn parses_bing_titles_urls_and_snippets() {
        let hits = parse_bing(BING, 5);
        assert_eq!(hits.len(), 2, "{hits:?}");
        assert_eq!(hits[0].title, "Rust Programming Language");
        assert_eq!(hits[0].url, "https://rust-lang.org/");
        assert_eq!(hits[0].snippet, "Rust is fast and memory-efficient.");
        assert_eq!(hits[1].title, "The Rust Book");
        assert_eq!(hits[1].url, "https://doc.rust-lang.org/book/");
        assert_eq!(hits[1].snippet, "The official book, free online.");
        assert_eq!(parse_bing(BING, 1).len(), 1);
        assert!(parse_bing("", 5).is_empty());
    }

    #[test]
    fn parses_ddg_titles_urls_and_snippets() {
        let hits = parse_results(DDG, 5);
        assert_eq!(hits.len(), 2, "{hits:?}");
        assert_eq!(hits[0].title, "Rust Programming & Language");
        assert_eq!(hits[0].url, "https://www.rust-lang.org/");
        assert!(hits[0].snippet.contains("reliable"), "{:?}", hits[0]);
        assert_eq!(hits[1].title, "The Rust Book");
        assert_eq!(hits[1].url, "https://doc.rust-lang.org/book/");
        assert_eq!(hits[1].snippet, "The official book, free online.");
    }

    #[test]
    fn honors_the_limit_and_handles_junk() {
        assert_eq!(parse_results(DDG, 1).len(), 1);
        assert!(parse_results(DDG, 0).is_empty());
        assert!(parse_results("", 5).is_empty());
        assert!(parse_results("<a class=\"result__a\" href=\"/local\">Local</a>", 5).is_empty());
    }

    #[test]
    fn builds_encoded_search_urls() {
        assert_eq!(
            bing_search_url("rust avi"),
            format!("{BING_URL}?q=rust+avi")
        );
        assert_eq!(ddg_search_url("rust avi"), format!("{DDG_URL}?q=rust+avi"));
        assert!(bing_search_url("c++ & rust").contains("c%2B%2B+%26+rust"));
    }

    #[test]
    fn lines_stay_compact() {
        let hit = SearchHit {
            title: "T".into(),
            url: "https://e.x/".into(),
            snippet: "x".repeat(400),
        };
        let line = hit.to_line();
        assert!(line.len() < 260, "{}", line.len());
        assert!(line.ends_with('…'));
    }
}
