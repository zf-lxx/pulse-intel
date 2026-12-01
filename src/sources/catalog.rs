//! 已用真实 HTTP 核对过的公开 RSS/Atom 源清单。
//! 内置官方 RSS 目录。用户新增源请在 `plugins/` 放置 TOML/JSON，不必改本文件。

use crate::model::{Category, SourceMeta};

use super::rss::RssSource;
use super::Source;

macro_rules! feed {
    ($id:literal, $name:literal, $cat:ident, $lang:literal, $url:literal, $notes:literal) => {
        SourceMeta::builtin($id, $name, Category::$cat, $lang, $url, $notes, true)
    };
    ($id:literal, $name:literal, $cat:ident, $lang:literal, $url:literal, $notes:literal, off) => {
        SourceMeta::builtin($id, $name, Category::$cat, $lang, $url, $notes, false)
    };
}

pub fn feeds() -> Vec<SourceMeta> {
    vec![
    // ---------- 国际通稿 / 综合 ----------
    feed!("bbc_top", "BBC 头条", International, "en", "https://feeds.bbci.co.uk/news/rss.xml", "官方 RSS，已核对"),
    feed!("bbc_world", "BBC 国际", International, "en", "https://feeds.bbci.co.uk/news/world/rss.xml", "官方 RSS，已核对"),
    feed!("bbc_business", "BBC 商业", International, "en", "https://feeds.bbci.co.uk/news/business/rss.xml", "官方 RSS，已核对"),
    feed!("guardian_world", "卫报 国际", International, "en", "https://www.theguardian.com/world/rss", "官方 RSS，已核对"),
    feed!("guardian_business", "卫报 商业", International, "en", "https://www.theguardian.com/business/rss", "官方 RSS，已核对"),
    feed!("guardian_economics", "卫报 经济", International, "en", "https://www.theguardian.com/business/economics/rss", "官方 RSS，已核对"),
    feed!("aljazeera", "半岛电视台", International, "en", "https://www.aljazeera.com/xml/rss/all.xml", "官方 RSS，已核对"),
    feed!("france24", "France 24", International, "en", "https://www.france24.com/en/rss", "官方 RSS，已核对"),
    feed!("france24_business", "France 24 商业", International, "en", "https://www.france24.com/en/business/rss", "官方 RSS，已核对"),
    feed!("dw_en", "德国之声 英语", International, "en", "https://rss.dw.com/xml/rss-en-all", "官方 RSS，已核对"),
    feed!("dw_world", "德国之声 国际", International, "en", "https://rss.dw.com/xml/rss-en-world", "官方 RSS，已核对"),
    feed!("npr_top", "NPR 头条", International, "en", "https://feeds.npr.org/1001/rss.xml", "官方 RSS，已核对"),
    feed!("npr_business", "NPR 商业", International, "en", "https://feeds.npr.org/1006/rss.xml", "官方 RSS，已核对"),
    feed!("nyt_home", "纽约时报 首页", International, "en", "https://rss.nytimes.com/services/xml/rss/nyt/HomePage.xml", "官方公开 RSS，正文可能需订阅"),
    feed!("nyt_business", "纽约时报 商业", International, "en", "https://rss.nytimes.com/services/xml/rss/nyt/Business.xml", "官方公开 RSS，正文可能需订阅"),
    feed!("nyt_economy", "纽约时报 经济", International, "en", "https://rss.nytimes.com/services/xml/rss/nyt/Economy.xml", "官方公开 RSS，正文可能需订阅"),
    feed!("sky_world", "Sky News 国际", International, "en", "https://feeds.skynews.com/feeds/rss/world.xml", "官方 RSS，已核对"),
    feed!("sky_business", "Sky News 商业", International, "en", "https://feeds.skynews.com/feeds/rss/business.xml", "官方 RSS，已核对"),
    // Reuters / AP / AFP 官方 RSS 已失效，改用 Google News 站点限定（公开 RSS）
    feed!("gnews_reuters", "Reuters（Google News）", International, "en", "https://news.google.com/rss/search?q=site:reuters.com+when:1d&hl=en-US&gl=US&ceid=US:en", "官方 feed 已关停；本源为 Google News 公开 RSS"),
    feed!("gnews_ap", "AP（Google News）", International, "en", "https://news.google.com/rss/search?q=site:apnews.com+when:1d&hl=en-US&gl=US&ceid=US:en", "AP 官网 RSS 返回 403；本源为 Google News 公开 RSS"),
    feed!("gnews_afp", "AFP（Google News）", International, "en", "https://news.google.com/rss/search?q=site:afp.com+when:1d&hl=en-US&gl=US&ceid=US:en", "AFP 官网 RSS 返回 403；本源为 Google News 公开 RSS"),

    // ---------- 市场 / 财经 ----------
    feed!("cnbc_top", "CNBC 头条", Markets, "en", "https://www.cnbc.com/id/100003114/device/rss/rss.html", "官方 RSS，已核对"),
    feed!("cnbc_business", "CNBC 商业", Markets, "en", "https://www.cnbc.com/id/10001147/device/rss/rss.html", "官方 RSS，已核对"),
    feed!("cnbc_investing", "CNBC 投资", Markets, "en", "https://www.cnbc.com/id/15839069/device/rss/rss.html", "官方 RSS，已核对"),
    feed!("cnbc_world", "CNBC 国际", Markets, "en", "https://www.cnbc.com/id/100727362/device/rss/rss.html", "官方 RSS，已核对"),
    feed!("cnbc_markets", "CNBC 市场", Markets, "en", "https://www.cnbc.com/id/20910258/device/rss/rss.html", "官方 RSS，已核对"),
    feed!("cnbc_energy", "CNBC 能源", Markets, "en", "https://www.cnbc.com/id/19836768/device/rss/rss.html", "官方 RSS，已核对"),
    feed!("marketwatch_top", "MarketWatch 头条", Markets, "en", "https://feeds.content.dowjones.io/public/rss/mw_topstories", "道琼斯公开 RSS，已核对"),
    feed!("marketwatch_markets", "MarketWatch 市场", Markets, "en", "https://feeds.content.dowjones.io/public/rss/mw_marketpulse", "道琼斯公开 RSS，已核对"),
    feed!("investing_news", "Investing.com 新闻", Markets, "en", "https://www.investing.com/rss/news.rss", "官方 RSS，已核对"),
    feed!("investing_commodities", "Investing.com 大宗商品", Markets, "en", "https://www.investing.com/rss/news_25.rss", "官方 RSS，已核对"),
    feed!("ft_home", "金融时报 首页", Markets, "en", "https://www.ft.com/?format=rss", "官方公开 RSS，正文可能需订阅"),
    feed!("ft_companies", "金融时报 公司", Markets, "en", "https://www.ft.com/companies?format=rss", "官方公开 RSS，正文可能需订阅"),
    feed!("wsj_markets", "华尔街日报 市场", Markets, "en", "https://feeds.content.dowjones.io/public/rss/RSSMarketsMain", "道琼斯公开 RSS，正文可能需订阅"),
    feed!("wsj_world", "华尔街日报 国际", Markets, "en", "https://feeds.content.dowjones.io/public/rss/RSSWorldNews", "道琼斯公开 RSS，正文可能需订阅"),
    feed!("seeking_alpha", "Seeking Alpha 快讯", Markets, "en", "https://seekingalpha.com/market_currents.xml", "官方 RSS，已核对"),

    // ---------- 能源 / 金属 ----------
    feed!("eia_press", "EIA 新闻稿", EnergyMetals, "en", "https://www.eia.gov/rss/press_rss.xml", "美国能源信息署官方 RSS"),
    feed!("eia_todayinenergy", "EIA Today in Energy", EnergyMetals, "en", "https://www.eia.gov/rss/todayinenergy.xml", "EIA 官方 RSS"),
    feed!("oilprice", "OilPrice", EnergyMetals, "en", "https://oilprice.com/rss/main", "官方 RSS，已核对"),
    feed!("wgc", "世界黄金协会", EnergyMetals, "en", "https://www.gold.org/rss.xml", "官方 RSS；更新频率较低"),
    feed!("gnews_oil", "原油（Google News）", EnergyMetals, "en", "https://news.google.com/rss/search?q=oil+OR+WTI+OR+Brent+OR+%22crude+oil%22+when:1d&hl=en-US&gl=US&ceid=US:en", "主题检索公开 RSS"),
    feed!("gnews_gold", "黄金（Google News）", EnergyMetals, "en", "https://news.google.com/rss/search?q=gold+price+OR+bullion+OR+XAU+when:1d&hl=en-US&gl=US&ceid=US:en", "主题检索公开 RSS"),
    feed!("gnews_kitco", "Kitco（Google News）", EnergyMetals, "en", "https://news.google.com/rss/search?q=site:kitco.com+when:1d&hl=en-US&gl=US&ceid=US:en", "Kitco 官方 RSS 已失效"),
    feed!("gnews_opec", "OPEC（Google News）", EnergyMetals, "en", "https://news.google.com/rss/search?q=site:opec.org+when:7d&hl=en-US&gl=US&ceid=US:en", "OPEC 官方 RSS 被 Cloudflare 拦截"),
    feed!("gnews_iea", "IEA（Google News）", EnergyMetals, "en", "https://news.google.com/rss/search?q=site:iea.org+when:7d&hl=en-US&gl=US&ceid=US:en", "未找到可用的 IEA 官方 RSS"),

    // ---------- 官方 / 宏观 ----------
    feed!("fed_all", "美联储 全部新闻稿", Official, "en", "https://www.federalreserve.gov/feeds/press_all.xml", "官方 RSS，已核对"),
    feed!("fed_monetary", "美联储 货币政策", Official, "en", "https://www.federalreserve.gov/feeds/press_monetary.xml", "官方 RSS，已核对"),
    feed!("bls_latest", "BLS 最新数据", Official, "en", "https://www.bls.gov/feed/bls_latest.rss", "官方 RSS，已核对（偶发 403）"),
    feed!("bea", "美国经济分析局", Official, "en", "https://apps.bea.gov/rss/rss.xml", "官方 RSS，已核对"),
    feed!("whitehouse", "白宫新闻", Official, "en", "https://www.whitehouse.gov/news/feed/", "官方 RSS，已核对"),
    feed!("fred_blog", "FRED 博客", Official, "en", "https://fredblog.stlouisfed.org/feed/", "圣路易斯联储官方博客 RSS"),
    feed!("ecb_press", "欧洲央行 新闻稿", Official, "en", "https://www.ecb.europa.eu/rss/press.html", "官方 RSS，已核对"),
    feed!("ecb_stat", "欧洲央行 统计", Official, "en", "https://www.ecb.europa.eu/rss/stat.html", "官方 RSS，已核对"),
    feed!("ecb_blog", "欧洲央行 博客", Official, "en", "https://www.ecb.europa.eu/rss/blog.html", "官方 RSS，已核对"),
    feed!("sec_press", "SEC 新闻稿", Official, "en", "https://www.sec.gov/news/pressreleases.rss", "官方 RSS，已核对"),
    feed!("boe_news", "英格兰银行 新闻", Official, "en", "https://www.bankofengland.co.uk/rss/news", "官方 RSS，已核对"),
    feed!("boj_en", "日本银行 英语", Official, "en", "https://www.boj.or.jp/en/rss/whatsnew.xml", "官方 RSS，已核对"),
    feed!("nbs_zxfb", "中国国家统计局 最新发布", Official, "zh", "https://www.stats.gov.cn/sj/zxfb/rss.xml", "官方 RSS，已核对"),
    feed!("nbs_sjjd", "中国国家统计局 数据解读", Official, "zh", "https://www.stats.gov.cn/sj/sjjd/rss.xml", "官方 RSS，已核对"),
    feed!("gov_cn", "中国政府网 推送", Official, "zh", "https://www.gov.cn/pushinfo/v150203/rss.xml", "官方 RSS；多为法规公文"),

    // ---------- 中文财经（官方 RSS 大多失效，用 Google News 公开检索）----------
    feed!("gnews_zh_markets", "中文市场要闻（Google News）", Chinese, "zh", "https://news.google.com/rss/search?q=%E9%BB%84%E9%87%91+OR+%E5%8E%9F%E6%B2%B9+OR+WTI+OR+%E7%BA%B3%E6%96%AF%E8%BE%BE%E5%85%8B+when:1d&hl=zh-CN&gl=CN&ceid=CN:zh-Hans", "黄金/原油/纳斯达克中文检索"),
    feed!("gnews_cls", "财联社（Google News）", Chinese, "zh", "https://news.google.com/rss/search?q=%E8%B4%A2%E8%81%94%E7%A4%BE+when:1d&hl=zh-CN&gl=CN&ceid=CN:zh-Hans", "未找到官方 RSS；关键词检索"),
    feed!("gnews_wallstreetcn", "华尔街见闻（Google News）", Chinese, "zh", "https://news.google.com/rss/search?q=%E5%8D%8E%E5%B0%94%E8%A1%97%E8%A7%81%E9%97%BB+when:1d&hl=zh-CN&gl=CN&ceid=CN:zh-Hans", "未找到官方 RSS；关键词检索"),
    feed!("gnews_eastmoney", "东方财富（Google News）", Chinese, "zh", "https://news.google.com/rss/search?q=site:eastmoney.com+when:1d&hl=zh-CN&gl=CN&ceid=CN:zh-Hans", "站点限定；可能含股吧帖"),
    feed!("gnews_stcn", "证券时报（Google News）", Chinese, "zh", "https://news.google.com/rss/search?q=site:stcn.com+when:1d&hl=zh-CN&gl=CN&ceid=CN:zh-Hans", "官方旧 RSS 已失效"),
    feed!("gnews_jin10", "金十（Google News）", Chinese, "zh", "https://news.google.com/rss/search?q=site:jin10.com+when:1d&hl=zh-CN&gl=CN&ceid=CN:zh-Hans", "未找到官方 RSS"),
    feed!("gnews_jiemian", "界面新闻（Google News）", Chinese, "zh", "https://news.google.com/rss/search?q=site:jiemian.com+when:1d&hl=zh-CN&gl=CN&ceid=CN:zh-Hans", "未找到官方 RSS"),
    feed!("gnews_optical", "光通信（Google News）", Chinese, "zh", "https://news.google.com/rss/search?q=%E5%85%89%E9%80%9A%E4%BF%A1+OR+%E5%85%89%E6%A8%A1%E5%9D%97+OR+Lumentum+OR+%E5%A4%A9%E5%AD%9A+OR+%E4%BA%A8%E9%80%9A%E5%85%89%E7%94%B5+when:1d&hl=zh-CN&gl=CN&ceid=CN:zh-Hans", "光通信/光模块主题检索"),
    feed!("gnews_cn_yields", "中文国债收益率（Google News）", Chinese, "zh", "https://news.google.com/rss/search?q=%E7%BE%8E%E5%80%BA+OR+%E5%9B%BD%E5%80%BA%E6%94%B6%E7%9B%8A%E7%8E%87+OR+%E5%8D%81%E5%B9%B4%E6%9C%9F%E7%BE%8E%E5%80%BA+when:1d&hl=zh-CN&gl=CN&ceid=CN:zh-Hans", "美债/收益率中文检索"),

    // ---------- 聚合主题 ----------
    feed!("gnews_semiconductor", "半导体（Google News）", Aggregate, "en", "https://news.google.com/rss/search?q=semiconductor+OR+SOX+OR+Nasdaq+OR+chip+when:1d&hl=en-US&gl=US&ceid=US:en", "主题检索公开 RSS"),
    feed!("gnews_treasury", "美债收益率（Google News）", Aggregate, "en", "https://news.google.com/rss/search?q=%22treasury+yield%22+OR+%2210-year%22+OR+Treasuries+when:1d&hl=en-US&gl=US&ceid=US:en", "主题检索公开 RSS"),

    // ---------- 交易所 / 公告 ----------
    feed!("prnewswire", "PR Newswire", Exchange, "en", "https://www.prnewswire.com/rss/news-releases-list.rss", "官方 RSS，已核对；信息较杂"),
    feed!("edgar_8k", "SEC EDGAR 8-K", Exchange, "en", "https://www.sec.gov/cgi-bin/browse-edgar?action=getcurrent&type=8-K&count=40&output=atom", "官方 Atom；噪音大，默认关闭。需要合规 User-Agent"),
    ]
}

pub fn all_rss() -> Vec<Box<dyn Source>> {
    feeds()
        .into_iter()
        .map(|meta| Box::new(RssSource::new(meta)) as Box<dyn Source>)
        .collect()
}

pub fn feed_count() -> usize {
    feeds().len()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn ids_unique_and_nonempty() {
        let mut seen = HashSet::new();
        for f in feeds() {
            assert!(!f.id.is_empty());
            assert!(!f.endpoint.is_empty());
            assert!(f.endpoint.starts_with("http"), "{}", f.id);
            assert!(seen.insert(f.id.clone()), "重复源 id: {}", f.id);
        }
        assert!(feeds().len() >= 40);
    }
}
