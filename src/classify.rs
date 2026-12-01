//! 根据标题与摘要给条目打上资产/话题标签。只做关键词匹配，不臆造正文。

#[derive(Clone, Copy)]
struct Rule {
    tag: &'static str,
    keys: &'static [&'static str],
}

const RULES: &[Rule] = &[
    Rule {
        tag: "oil",
        keys: &[
            "原油", "石油", "油价", "燃油", "汽油", "柴油", "布伦特", "霍尔木兹", "欧佩克",
            "wti", "brent", "crude", "oil price", "oil prices", "opec", "gasoline",
            "diesel", "hormuz", "petroleum", "heating oil", "oil market",
        ],
    },
    Rule {
        tag: "gold",
        keys: &[
            "黄金", "金价", "金市", "金银", "白银", "铂金", "避险",
            "gold price", "gold prices", "bullion", "xau", "kitco",
            "world gold council", "silver price", "precious metal",
        ],
    },
    Rule {
        tag: "semiconductor",
        keys: &[
            "半导体", "芯片", "晶圆", "台积电", "费城半导体", "光刻",
            "semiconductor", "semiconductors", "chipmaker", "chipmakers",
            "foundry", "tsmc", "asml", "sox", "nvidia", "英伟达", "nvda",
        ],
    },
    Rule {
        tag: "tech",
        keys: &[
            "纳斯达克", "科技股", "科技", "人工智能",
            "nasdaq", "magnificent 7", "big tech", "faang", "nq futures",
            "nq-f", "tech stock", "technology stock", " Magnificent",
        ],
    },
    Rule {
        tag: "optical",
        keys: &[
            "光通信", "光模块", "光芯片", "光电", "剑桥科技", "亨通光电", "天孚通信", "协创数据",
            "lumentum", "lite", "cpo", "optical module", "optical comm", "coherent",
        ],
    },
    Rule {
        tag: "yields",
        keys: &[
            "国债", "美债", "中债", "收益率", "十年期", "两年期", "倒挂", "国债收益率",
            "treasury yield", "treasuries", "bond yield", "10-year", "10 year",
            "2-year", "30-year", "tlt", "yield curve",
        ],
    },
    Rule {
        tag: "macro",
        keys: &[
            "美联储", "央行", "降息", "加息", "利率决议", "非农", "通胀", "cpi", "ppi",
            "失业率", "统计局", "发改委", "pmi",
            "federal reserve", "fomc", "interest rate", "inflation", "payrolls",
            "ecb", "bank of england", "bank of japan", "central bank",
        ],
    },
];

/// 话题名（CLI）到标签的映射。
pub fn topic_to_tag(topic: &str) -> Option<&'static str> {
    match topic.trim().to_ascii_lowercase().as_str() {
        "oil" | "crude" | "wti" | "brent" | "原油" | "石油" | "油价" | "油" => Some("oil"),
        "gold" | "黄金" | "金价" | "金" | "xau" => Some("gold"),
        "tech" | "nasdaq" | "科技" | "科技股" | "纳斯达克" => Some("tech"),
        "semi" | "sox" | "semiconductor" | "chip" | "半导体" | "芯片" => Some("semiconductor"),
        "optical" | "cpo" | "光通信" | "光模块" | "lite" => Some("optical"),
        "yields" | "yield" | "treasury" | "bond" | "国债" | "美债" | "收益率" => Some("yields"),
        "macro" | "fed" | "宏观" | "美联储" => Some("macro"),
        "all" | "any" | "*" | "全部" => None,
        other if other.is_empty() => None,
        _ => None,
    }
}

pub fn classify(title: &str, summary: Option<&str>) -> Vec<String> {
    let mut blob = title.to_string();
    if let Some(s) = summary {
        blob.push('\n');
        blob.push_str(s);
    }
    let lower = blob.to_lowercase();
    let mut tags = Vec::new();
    for rule in RULES {
        if rule.keys.iter().any(|k| lower.contains(&k.to_lowercase())) {
            tags.push(rule.tag.to_string());
        }
    }
    // 科技与半导体经常同现；有半导体时也打上 tech，便于「科技股」查询
    if tags.iter().any(|t| t == "semiconductor" || t == "optical") && !tags.iter().any(|t| t == "tech") {
        tags.push("tech".to_string());
    }
    tags
}

pub fn known_topics() -> &'static [&'static str] {
    &["all", "oil", "gold", "tech", "semiconductor", "optical", "yields", "macro"]
}

/// 把用户输入的标签/别名收成内部 tag；无法识别时保留原值（便于插件自定义标签）。
pub fn normalize_tag(raw: &str) -> String {
    let s = raw.trim();
    if s.is_empty() {
        return String::new();
    }
    topic_to_tag(s).unwrap_or(s).to_string()
}

/// 支持重复传入或逗号分隔：`--tag oil,gold` / `--tag 油 --tag 黄金`。
pub fn parse_tag_list(values: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    for v in values {
        for part in v.split(|c| c == ',' || c == '，' || c == '/') {
            let t = normalize_tag(part);
            if !t.is_empty() && t != "all" && !out.iter().any(|x| x == &t) {
                out.push(t);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_oil_zh_and_en() {
        let t = classify("WTI 原油暴涨 3%", Some("Brent also jumped after OPEC comments"));
        assert!(t.contains(&"oil".into()));
    }

    #[test]
    fn classifies_gold_and_yields() {
        let t = classify("金价回落，美债收益率上行", None);
        assert!(t.contains(&"gold".into()));
        assert!(t.contains(&"yields".into()));
    }

    #[test]
    fn optical_implies_tech() {
        let t = classify("Lumentum beats, 光模块需求上升", None);
        assert!(t.contains(&"optical".into()));
        assert!(t.contains(&"tech".into()));
    }

    #[test]
    fn topic_aliases() {
        assert_eq!(topic_to_tag("原油"), Some("oil"));
        assert_eq!(topic_to_tag("纳斯达克"), Some("tech"));
        assert_eq!(topic_to_tag("all"), None);
    }
}
