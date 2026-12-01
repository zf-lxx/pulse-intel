//! 中英别名与无空格中文查询拆分。
//! 组内任一写法命中即可，组与组之间仍是 AND。

/// 别名组：同一概念的中英（及常见异写）写法。
const GROUPS: &[&[&str]] = &[
    &["DeepSeek", "深度求索"],
    &["Ascend", "昇腾", "升腾"],
    &["Huawei", "华为"],
    &["inference code", "推理代码"],
    &[
        "open-source",
        "open sourced",
        "open-sourced",
        "opens production",
        "开源",
    ],
    &["embodied intelligence", "具身智能"],
    &["Liang Wenfeng", "梁文锋"],
    &["large language model", "LLM", "大模型"],
];

/// 出现在无空格句子里、本身不是检索意图的词。
const STOP: &[&str] = &[
    "今晚", "今天", "今日", "昨天", "昨日", "明天", "最近", "刚刚", "目前", "现在",
    "新闻", "消息", "报道", "最大", "关于", "怎么", "什么", "这个", "那个", "一下",
    "相关", "还有", "以及", "一个", "我们", "他们", "可以", "不是", "就是",
];

fn is_cjk(c: char) -> bool {
    let u = c as u32;
    (0x3400..=0x9FFF).contains(&u) || (0xF900..=0xFAFF).contains(&u) || (0x20000..=0x2FA1F).contains(&u)
}

fn norm(s: &str) -> String {
    s.chars()
        .filter(|c| !c.is_whitespace() && *c != '"' && *c != '\'')
        .collect::<String>()
        .to_lowercase()
}

fn is_stop(tok: &str) -> bool {
    let t = tok.trim();
    if t.is_empty() || t == "*" || t.eq_ignore_ascii_case("AND") || t.eq_ignore_ascii_case("OR") || t.eq_ignore_ascii_case("NOT")
    {
        return true;
    }
    let chars: Vec<char> = t.chars().collect();
    if chars.len() == 1 && (is_cjk(chars[0]) || !chars[0].is_ascii_alphanumeric()) {
        return true;
    }
    STOP.iter().any(|s| t == *s)
}

struct Lexeme {
    needle: String,
    group: usize,
    char_len: usize,
}

fn lexemes() -> Vec<Lexeme> {
    let mut out = Vec::new();
    for (gi, group) in GROUPS.iter().enumerate() {
        for alias in *group {
            let needle = norm(alias);
            if needle.is_empty() {
                continue;
            }
            out.push(Lexeme {
                char_len: needle.chars().count(),
                needle,
                group: gi,
            });
        }
    }
    out.sort_by(|a, b| b.char_len.cmp(&a.char_len).then_with(|| a.needle.cmp(&b.needle)));
    out
}

fn longest_alias(chars: &[char], i: usize, lex: &[Lexeme]) -> Option<(usize, usize)> {
    let remain = chars.len() - i;
    if remain == 0 {
        return None;
    }
    let slice: String = chars[i..].iter().collect::<String>().to_lowercase();
    for l in lex {
        if l.char_len <= remain && slice.starts_with(&l.needle) {
            return Some((l.char_len, l.group));
        }
    }
    None
}

fn scan_token(token: &str, lex: &[Lexeme], used: &mut Vec<usize>, leftover: &mut Vec<String>) {
    let compact: String = token
        .chars()
        .filter(|c| *c != '"' && *c != '\'')
        .collect();
    if compact.is_empty() {
        return;
    }
    let chars: Vec<char> = compact.chars().collect();
    // 整个 token 正好是某个别名
    if let Some((len, gid)) = longest_alias(&chars, 0, lex) {
        if len == chars.len() {
            if !used.contains(&gid) {
                used.push(gid);
            }
            return;
        }
    }
    let mut i = 0;
    let mut found_alias = false;
    while i < chars.len() {
        if let Some((len, gid)) = longest_alias(&chars, i, lex) {
            if !used.contains(&gid) {
                used.push(gid);
            }
            found_alias = true;
            i += len;
            continue;
        }
        let c = chars[i];
        if is_cjk(c) {
            let start = i;
            i += 1;
            while i < chars.len() && is_cjk(chars[i]) && longest_alias(&chars, i, lex).is_none() {
                i += 1;
            }
            let tok: String = chars[start..i].iter().collect();
            if !is_stop(&tok) {
                leftover.push(tok);
            }
        } else if c.is_ascii_alphanumeric() {
            let start = i;
            i += 1;
            while i < chars.len()
                && (chars[i].is_ascii_alphanumeric() || chars[i] == '-' || chars[i] == '.')
                && longest_alias(&chars, i, lex).is_none()
            {
                i += 1;
            }
            let tok: String = chars[start..i].iter().collect();
            if !is_stop(&tok) {
                leftover.push(tok);
            }
        } else {
            i += 1;
        }
    }
    // 纯英文单词且未被别名命中：保留原 token（例如 oil、price）
    if !found_alias && leftover.is_empty() && !is_stop(&compact) {
        leftover.push(compact);
    }
}

/// 把用户查询拆成别名组。每组内是同义词（OR），组之间是 AND。
pub fn query_groups(q: &str) -> Vec<Vec<String>> {
    let lex = lexemes();
    let mut used: Vec<usize> = Vec::new();
    let mut leftover: Vec<String> = Vec::new();
    for token in q.split_whitespace() {
        let t = token.replace('"', " ").replace('\'', " ");
        for part in t.split_whitespace() {
            if part.is_empty() {
                continue;
            }
            scan_token(part, &lex, &mut used, &mut leftover);
        }
    }
    let mut out: Vec<Vec<String>> = Vec::new();
    for gid in used {
        let group = GROUPS[gid]
            .iter()
            .map(|s| s.to_string())
            .collect::<Vec<_>>();
        out.push(group);
    }
    for tok in leftover {
        let n = norm(&tok);
        if n.is_empty() {
            continue;
        }
        if out.iter().any(|g| g.iter().any(|a| norm(a) == n)) {
            continue;
        }
        out.push(vec![tok]);
    }
    out
}

/// 文本是否命中全部查询组（组内任一写法即可）。
pub fn haystack_matches(hay: &str, groups: &[Vec<String>]) -> bool {
    let hay_l = hay.to_lowercase();
    groups.iter().all(|g| {
        g.iter().any(|t| {
            let n = t.to_lowercase();
            !n.is_empty() && hay_l.contains(&n)
        })
    })
}

/// FTS5 表达式：组内 OR，组间 AND。仅用于组内词都不少于 3 个字符的情况。
pub fn fts_groups(groups: &[Vec<String>]) -> String {
    groups
        .iter()
        .map(|g| {
            let parts: Vec<String> = g.iter().map(|t| format!("\"{t}\"")).collect();
            if parts.len() == 1 {
                parts.into_iter().next().unwrap()
            } else {
                format!("({})", parts.join(" OR "))
            }
        })
        .collect::<Vec<_>>()
        .join(" AND ")
}

pub fn group_is_fts_safe(group: &[String]) -> bool {
    group.iter().all(|t| t.chars().count() >= 3)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn flats(q: &str) -> Vec<Vec<String>> {
        query_groups(q)
    }

    fn group_has(groups: &[Vec<String>], needle: &str) -> bool {
        let n = needle.to_lowercase();
        groups
            .iter()
            .any(|g| g.iter().any(|t| t.to_lowercase() == n))
    }

    #[test]
    fn expands_chinese_alias() {
        let g = flats("深度求索");
        assert_eq!(g.len(), 1);
        assert!(group_has(&g, "DeepSeek"));
        assert!(group_has(&g, "深度求索"));
    }

    #[test]
    fn splits_unspaced_headline() {
        let g = flats("DeepSeek开源昇腾推理代码");
        assert!(group_has(&g, "DeepSeek"));
        assert!(group_has(&g, "开源"));
        assert!(group_has(&g, "昇腾"));
        assert!(group_has(&g, "推理代码"));
        assert!(g.len() >= 4);
    }

    #[test]
    fn english_title_matches_chinese_query() {
        let title = "DeepSeek Opens Production Inference Code for Huawei Ascend Chips - www.tokenpost.com";
        assert!(haystack_matches(title, &query_groups("深度求索")));
        assert!(haystack_matches(title, &query_groups("昇腾")));
        assert!(haystack_matches(title, &query_groups("华为")));
        assert!(haystack_matches(title, &query_groups("开源昇腾推理代码")));
        assert!(haystack_matches(title, &query_groups("DeepSeek开源昇腾推理代码")));
        assert!(!haystack_matches(title, &query_groups("原油")));
    }

    #[test]
    fn short_cjk_without_alias_stays() {
        let g = flats("油价");
        assert_eq!(g, vec![vec!["油价".to_string()]]);
    }

    #[test]
    fn spaced_english_unchanged() {
        let g = flats("oil price");
        assert_eq!(g, vec![vec!["oil".to_string()], vec!["price".to_string()]]);
    }

    #[test]
    fn drops_sentence_glue() {
        let g = flats("今晚DeepSeek开源了昇腾");
        assert!(group_has(&g, "DeepSeek"));
        assert!(group_has(&g, "开源"));
        assert!(group_has(&g, "昇腾"));
        assert!(!group_has(&g, "今晚"));
        assert!(!group_has(&g, "了"));
    }
}
