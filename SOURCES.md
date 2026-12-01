# 新闻源调研与核对记录

核对时间：2026-12-01，从本环境发起真实 HTTP（友善 User-Agent，超时约 18–20s）。只收录当时可用的公开 RSS/Atom/API；失效或需登录/付费墙的写入「放弃」一节。时间均以亚洲/上海 (UTC+8) 记录。

规则：用户新增渠道请用 `plugins/` 文本插件，不必改 `catalog.rs`。同 id 时插件覆盖内置。

## 已接入且核对可用（内置）

### 国际通稿

| id | 端点 | 语言 | 类型 | 备注 |
| --- | --- | --- | --- | --- |
| bbc_top / bbc_world / bbc_business | https://feeds.bbci.co.uk/news/{rss,world/rss,business/rss}.xml | en | 官方 RSS | 通 |
| guardian_world / business / economics | https://www.theguardian.com/{world,business,business/economics}/rss | en | 官方 RSS | 通 |
| aljazeera | https://www.aljazeera.com/xml/rss/all.xml | en | 官方 RSS | 通 |
| france24 / france24_business | https://www.france24.com/en/rss 等 | en | 官方 RSS | 通 |
| dw_en / dw_world | https://rss.dw.com/xml/rss-en-all 等 | en | 官方 RSS | 通；`rss-en-business` 返回空错误 |
| npr_top / npr_business | https://feeds.npr.org/1001/rss.xml、1006 | en | 官方 RSS | 通 |
| nyt_home / business / economy | https://rss.nytimes.com/services/xml/rss/nyt/... | en | 官方公开 RSS | 通，正文可能需订阅 |
| sky_world / sky_business | https://feeds.skynews.com/feeds/rss/{world,business}.xml | en | 官方 RSS | 通 |
| gnews_reuters / gnews_ap / gnews_afp | Google News `site:` + when:1d | en | 公开检索 RSS | 官方 Reuters/AP/AFP RSS 已关停或 403 |

### 市场财经

| id | 端点 | 语言 | 类型 | 备注 |
| --- | --- | --- | --- | --- |
| cnbc_top / business / investing / world / markets / energy | https://www.cnbc.com/id/{id}/device/rss/rss.html | en | 官方 RSS | 通 |
| marketwatch_top / markets | https://feeds.content.dowjones.io/public/rss/mw_{topstories,marketpulse} | en | 道琼斯公开 RSS | 通 |
| investing_news / investing_commodities | https://www.investing.com/rss/news.rss、news_25.rss | en | 官方 RSS | 通 |
| ft_home / ft_companies | https://www.ft.com/?format=rss 等 | en | 官方公开 RSS | 通，正文可能需订阅 |
| wsj_markets / wsj_world | https://feeds.content.dowjones.io/public/rss/RSS{MarketsMain,WorldNews} | en | 道琼斯公开 RSS | 通，正文可能需订阅 |
| seeking_alpha | https://seekingalpha.com/market_currents.xml | en | 官方 RSS | 通 |
| yahoo_finance | https://feeds.finance.yahoo.com/rss/2.0/headline | en | 官方 RSS | 代码可在配置中改 |

### 能源金属

| id | 端点 | 语言 | 类型 | 备注 |
| --- | --- | --- | --- | --- |
| eia_press / eia_todayinenergy | https://www.eia.gov/rss/{press_rss,todayinenergy}.xml | en | 官方 RSS | 通 |
| oilprice | https://oilprice.com/rss/main | en | 官方 RSS | 通 |
| wgc | https://www.gold.org/rss.xml | en | 官方 RSS | 通，更新较慢 |
| gnews_oil / gold / kitco / opec / iea | Google News 主题或 site: | en | 公开检索 | Kitco/OPEC/IEA 官方 RSS 不可用时的替代 |

### 官方宏观

| id | 端点 | 语言 | 类型 | 备注 |
| --- | --- | --- | --- | --- |
| fed_all / fed_monetary | https://www.federalreserve.gov/feeds/press_{all,monetary}.xml | en | 官方 RSS | 通 |
| bls_latest | https://www.bls.gov/feed/bls_latest.rss | en | 官方 RSS | 通，偶发 403 |
| bea | https://apps.bea.gov/rss/rss.xml | en | 官方 RSS | 通 |
| whitehouse | https://www.whitehouse.gov/news/feed/ | en | 官方 RSS | 通 |
| fred_blog | https://fredblog.stlouisfed.org/feed/ | en | 官方博客 | 通 |
| ecb_press / stat / blog | https://www.ecb.europa.eu/rss/{press,stat,blog}.html | en | 官方 RSS | 通 |
| sec_press | https://www.sec.gov/news/pressreleases.rss | en | 官方 RSS | 通 |
| boe_news | https://www.bankofengland.co.uk/rss/news | en | 官方 RSS | 通 |
| boj_en | https://www.boj.or.jp/en/rss/whatsnew.xml | en | 官方 RSS | 通 |
| nbs_zxfb / nbs_sjjd | https://www.stats.gov.cn/sj/{zxfb,sjjd}/rss.xml | zh | 官方 RSS | 通；无时区时间按上海解释 |
| gov_cn | https://www.gov.cn/pushinfo/v150203/rss.xml | zh | 官方 RSS | 通，多为法规公文 |

### 中文财经（Google News 公开检索）

| id | 查询 | 备注 |
| --- | --- | --- |
| gnews_zh_markets | 黄金 OR 原油 OR WTI OR 纳斯达克 when:1d | 通，条目较多 |
| gnews_cls / gnews_wallstreetcn | 关键词「财联社」「华尔街见闻」 | 通，数量不多 |
| gnews_eastmoney / stcn / jin10 / jiemian | site: 限定 | 通；东方财富可能含股吧 |
| gnews_optical / gnews_cn_yields | 光通信/光模块；美债/收益率 | 通 |
| gnews_semiconductor / gnews_treasury | 英文主题 | 通 |

### 交易所 / 聚合 / 可选

| id | 端点 | 备注 |
| --- | --- | --- |
| prnewswire | https://www.prnewswire.com/rss/news-releases-list.rss | 通，较杂 |
| edgar_8k | SEC Atom 8-K | 通（需合规 UA），噪音大，默认关闭 |
| gdelt | https://api.gdeltproject.org/api/v2/doc/doc | 免费 API，需约 5 秒/次，过密 429 |
| newsapi / finnhub | 官方 API | 需密钥，默认关闭 |

另有示例插件 `plugins/example-gnews-copper.toml`（id=`gnews_copper`）。

## 抖音热榜

公开落地页 <https://so-landing.douyin.com/landings/hotlist> 无需登录。页面自己请求的 JSON 也可匿名访问：

`GET https://so-landing.douyin.com/aweme/v1/hot/search/list/?detail_list=1&board_type=…&board_sub_type=…&aid=581610&version_code=32.3.0`

请求头带 `Referer: https://so-landing.douyin.com/landings/hotlist` 与普通 User-Agent。不要携带 `douyin_web_id`、cookie，也不要伪造登录。不要调用需要开放平台审核的 `open.douyin.com`。

内置源（默认启用，同一主机严格限频，每轮 ingest 每源最多请求 1 次，失败有限重试）：

| id | 名称 | board_type / board_sub_type |
| --- | --- | --- |
| douyin_hot | 抖音热点榜 | 0 / （空） |
| douyin_seeding | 抖音种草榜 | 2 / seeding |
| douyin_ent | 抖音娱乐榜 | 2 / 2 |
| douyin_society | 抖音社会榜 | 2 / 4 |
| douyin_challenge | 抖音挑战榜 | 2 / hotspot_challenge |

不默认采集本地/城市榜。这是公开落地页接口，无官方 SLA，路径或字段可能变更。

解析 `data.word_list`：`word` 为标题，`hot_value` / `position` 写入摘要「第N名 · 热度」，`event_time` 为 Unix 秒（按 UTC 入库、北京时间展示），整榜 `data.active_time` 为无时区北京时间。条目 URL 使用 iesdouyin 公开分享链，不含用户或设备参数。

## 微博热搜（未接入）

未接入微博热搜抓取。官方页面（s.weibo.com/top/summary、weibo.com/ajax/side/hotSearch）会进入访客系统或返回 403，需要登录或绕过墙，本工具不做这类抓取。第三方「今日热榜」页面 https://tophub.today/n/KqndgxeLl9 不是官方源，不会去抓取其 HTML。今日热榜官方 API 在 https://www.tophubdata.com/ ，属于带密钥的开放平台，不是免登录 RSS。若以后提供 TopHub 密钥，再用环境变量做成可选插件源。

## 尝试但放弃

| 源 | 端点或方式 | 原因 |
| --- | --- | --- |
| Reuters 官方 | feeds.reuters.com、reutersagency.com/feed/ | SSL 失败或 404；官方公共 RSS 已停 |
| AP 官方 | apnews.com/index.rss | 403（bot check） |
| AFP 官方 | afp.com RSS | 403 Access Denied |
| MarketWatch realtime | mw_realtimeheadlines | 200 但条目停在 2025-06，已冻结 |
| BusinessWire 样例 URL | feed.businesswire.com/... | 200 但频道为空 |
| DW business | rss-en-business | 「no feed by that name」 |
| EIA 部分旧路径 | petroleum weekly / STEO rss | 404 |
| OPEC 官方 RSS | opec.org 多个 | Cloudflare 403 |
| IEA 官方 RSS | iea.org/news.rss 等 | 404 |
| Kitco 官方 RSS | kitco.com 多个旧地址 | 404 或返回 HTML |
| Mining.com | /feed/ | 403 |
| Treasury / TreasuryDirect | 多个猜测路径 | 超时或 HTML/404 |
| White House 根 /feed/ | 404（news/feed/ 可用） | |
| BEA 旧地址 | bea.gov/rss.xml | 404（apps.bea.gov 可用） |
| CFTC | 猜测路径 | 404 或 HTML |
| EDGAR（无合规 UA 时） | 403；正确 UA 后可用 | |
| IMF / World Bank / BIS | 429、500 或 404 | |
| 新华社 rss.xinhuanet.com | 500/404，旧地址失效 | |
| 新浪财经官方 RSS | 空 feed 或失败 | |
| 人民网财经 RSS | 可用但条目停在 2025-06，视为过期 | |
| 澎湃 / 第一财经 / 界面 / 中证网 / 证券时报 官方 RSS | 404 或旧接口失效 | |
| 中国人民银行 / 发改委 / 证监会 | 无可用官方 RSS（HTML 或失败） | |
| CME Group | 超时或 404 | |
| Nasdaq RSS | 超时 | |
| RSSHub / 第三方全文桥 | 未接入：属于第三方抓取转发，不是官方公开源 | |
| NewsAPI / Finnhub 无密钥时 | 作为可选插件保留，默认不启用 | |

## 时间处理

入库使用 UTC。源时间带 Z 或明确偏移时按其偏移转换；**完全没有时区时不当成 UTC**，而按该渠道假设时区解释：中文源或 `language=zh`、以及插件 `timezone` 字段默认 `Asia/Shanghai`，其它源也优先使用配置默认时区（Asia/Shanghai）。人类可读输出与 `--json`/`--csv` 的 `*_beijing` 字段均为北京时间并带「亚洲/上海 (UTC+8)」标签。
