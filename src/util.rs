use sha2::{Digest, Sha256};

pub fn strip_html(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut in_tag = false;
    for ch in input.chars() {
        match ch {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => out.push(ch),
            _ => {}
        }
    }
    decode_entities(&out)
}

pub fn decode_entities(s: &str) -> String {
    let mut out = s
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&apos;", "'")
        .replace("&nbsp;", " ")
        .replace("&#x2019;", "’")
        .replace("&#x2018;", "‘")
        .replace("&#8217;", "’")
        .replace("&#8216;", "‘")
        .replace("&rsquo;", "’")
        .replace("&lsquo;", "‘")
        .replace("&mdash;", "—")
        .replace("&ndash;", "–");
    // numeric &#NNN; and &#xHH;
    while let Some(start) = out.find("&#") {
        let rest = &out[start + 2..];
        let (hex, digits) = if rest.starts_with('x') || rest.starts_with('X') {
            (true, &rest[1..])
        } else {
            (false, rest)
        };
        if let Some(end) = digits.find(';') {
            let num = &digits[..end];
            let ch = if hex {
                u32::from_str_radix(num, 16).ok().and_then(char::from_u32)
            } else {
                num.parse::<u32>().ok().and_then(char::from_u32)
            };
            if let Some(ch) = ch {
                let finish = start + 2 + if hex { 1 } else { 0 } + end + 1;
                out.replace_range(start..finish, &ch.to_string());
                continue;
            }
        }
        break;
    }
    collapse_ws(&out)
}

pub fn collapse_ws(s: &str) -> String {
    let t = s.split_whitespace().collect::<Vec<_>>().join(" ");
    t.trim().to_string()
}

pub fn normalize_url(raw: &str) -> String {
    let raw = raw.trim();
    let Ok(mut u) = url::Url::parse(raw) else {
        return raw.to_string();
    };
    u.set_fragment(None);
    if let Some(host) = u.host_str().map(|h| h.to_ascii_lowercase()) {
        let _ = u.set_host(Some(&host));
    }
    // 丢掉常见追踪参数
    let pairs: Vec<(String, String)> = u
        .query_pairs()
        .filter(|(k, _)| {
            let k = k.to_ascii_lowercase();
            !(k.starts_with("utm_") || k == "fbclid" || k == "gclid" || k == "ocid")
        })
        .map(|(k, v)| (k.into_owned(), v.into_owned()))
        .collect();
    if pairs.is_empty() {
        u.set_query(None);
    } else {
        u.query_pairs_mut().clear();
        for (k, v) in &pairs {
            u.query_pairs_mut().append_pair(k, v);
        }
    }
    let mut s = u.to_string();
    if s.ends_with('/') && u.path() != "/" && u.query().is_none() {
        s.pop();
    }
    s
}

pub fn content_hash(title: &str, url: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(collapse_ws(&title.to_lowercase()).as_bytes());
    hasher.update(b"\n");
    hasher.update(normalize_url(url).as_bytes());
    hex::encode(hasher.finalize())
}

pub fn looks_cjk(s: &str) -> bool {
    s.chars().any(|c| {
        let u = c as u32;
        (0x4E00..=0x9FFF).contains(&u)
            || (0x3400..=0x4DBF).contains(&u)
            || (0x3040..=0x30FF).contains(&u)
    })
}

pub fn detect_language(text: &str, fallback: &str) -> String {
    if looks_cjk(text) {
        "zh".into()
    } else {
        fallback.to_string()
    }
}

pub fn truncate(s: &str, max_chars: usize) -> String {
    let mut out = String::new();
    for (i, ch) in s.chars().enumerate() {
        if i >= max_chars {
            out.push('…');
            break;
        }
        out.push(ch);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_and_entities() {
        assert_eq!(strip_html("<p>油价 &amp; 黄金</p>"), "油价 & 黄金");
    }

    #[test]
    fn hash_stable_and_url_normalized() {
        let a = content_hash("Hello", "https://EX.com/a/?utm_source=x");
        let b = content_hash("hello", "https://ex.com/a");
        assert_eq!(a, b);
    }
}
