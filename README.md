# pulse-intel

面向「刚刚发生了什么」的公开信息收集与检索 CLI。插件式渠道（源）、高并发采集、SQLite + FTS5 沉淀，默认中文输出，时间一律按东八区北京时间解释与展示。

二进制名为 `pulse-intel`。

## 构建与运行

需要 Rust 1.85+（edition 2021）。在仓库根目录：

```bash
cargo build --release
# 或在开发时
cargo run -- sources
```

磁盘紧张时可把编译产物目录指到别处，例如：

```bash
export CARGO_TARGET_DIR=/tmp/pulse-intel-target
cargo test
cargo run -- ingest
cargo run -- what --topic oil --hours 24
```

可复制 `pulse.toml.example` 为 `pulse.toml` 后修改并发、超时、数据库路径、插件目录、Yahoo 代码等。需要密钥的渠道（NewsAPI、Finnhub）只走环境变量 `NEWSAPI_KEY`、`FINNHUB_API_KEY`，不要把密钥写进仓库。

## 常用命令

```bash
# 列出渠道（源）：id、名称、分类、启用状态、语言
pulse-intel sources
pulse-intel channels          # 别名

# 采集
pulse-intel ingest
pulse-intel ingest --source oilprice --dry-run

# 关键字 + 渠道 + 时间段 + 标签（可组合；关键字可省略）
pulse-intel search 油价 --source oilprice
pulse-intel search 加息 --source bbc_business --source fed_all --since 24h
pulse-intel search --tag oil --since "2026-12-01 14:00" --until "2026-12-01 16:30"
pulse-intel search 油价 --channel "OilPrice" --since 6h

# 「刚刚发生了什么」，按话题分组
pulse-intel what --topic gold --since 09:00 --until 11:30
pulse-intel what 原油 --hours 24

# 模型增强（可选）：批量补标签 + 一句话中文摘要，不阻塞采集
# 需要在配置 [llm] 里 enabled=true、base_url、model（密钥走环境变量）
pulse-intel enrich --dry-run   # 只看待处理数量
pulse-intel enrich --limit 50  # 只处理尚未打标签且未模型处理的条目
pulse-intel enrich --all       # 包含已有标签的未处理条目
pulse-intel enrich --force --source cnbc_business  # 重新处理已处理过的条目

# 机器翻译（可选）：把外语条目的标题与摘要译成中文
# 需要在配置 [translate] 里 enabled=true、base_url（令牌走 MT_API_TOKEN 或本地未入库配置）
pulse-intel translate --dry-run   # 只看待翻译数量
pulse-intel translate --limit 50  # 翻译尚未处理的条目
pulse-intel translate --force --source cnbc_business  # 重译
# enabled=true 且 auto=true 时，ingest / watch 结束后会自动翻译待处理条目

# 原文抓取：抓取正文全文（目前支持 linux.do / idcflare.com / 什么值得买）
pulse-intel fetch-fulltext --dry-run
pulse-intel fetch-fulltext --source linuxdo_latest --limit 20
pulse-intel fetch-fulltext --source smzdm_post --limit 20
pulse-intel fetch-fulltext --source idcflare_latest --force   # 重试失败/不支持的条目

# 其它
pulse-intel show 42
pulse-intel tags
pulse-intel stats
pulse-intel export --tag oil --since 24h --format csv -o oil.csv
pulse-intel sources test oilprice
pulse-intel sources show bbc_business
pulse-intel sources reload
pulse-intel config
pulse-intel completions bash

# 周归档：把超出 7 天保留窗口的旧数据压缩到本地（不是扔掉），查询仍可读回
pulse-intel archive --dry-run
pulse-intel archive
pulse-intel archive list
pulse-intel search 原油 --since 2026-11-01          # 打开与时间窗相交的周切片
pulse-intel search 原油 --live-only                 # 只查热库
pulse-intel search 原油 --all-archives              # 无时间窗时也搜全部历史归档

# 只读查询服务
pulse-intel serve --bind 127.0.0.1:8787
pulse-intel serve --bind 0.0.0.0:8787 --token "$PULSE_INTEL_TOKEN"
curl 'http://127.0.0.1:8787/what?topic=oil&hours=24'
```

`--source` / `--channel` 可重复或逗号分隔，接受渠道 **id** 或 **显示名**。未知渠道会报错并提示先运行 `sources`。

`--since` / `--until`（别名 `--from` / `--to`）按北京时间解释，精度到分钟，例如 `15m`、`24h`、`today`、`昨天`、`14:00`、`14:00-16:30`、`2026-12-01`、`2026-12-01 14:00`。`--hours` 是「从现在往前 N 小时」的快捷方式；若同时给了 since/until，以 since/until 为准。

给人看的时间都会标注「亚洲/上海 (UTC+8)」。`--json` / `--csv` 同时保留 UTC 的 RFC3339，并增加 `published_at_beijing`、`ingested_at_beijing`。

## 归档与查询范围

热库（SQLite）默认只保留最近 7 个日历天（亚洲/上海）。更旧的条目按北京时间 ISO 周写入数据库同级的 `archives/items-YYYY-Www.jsonl.zst`，并带 sidecar 索引与 `manifest.json`。成功写入并校验后才从热库删除这些行，压缩包里的数据会保留，查询会自动合并。

- 指定 `--since` / `--until` 时，只打开与时间窗口相交的周切片，不会解压全部历史。
- 未指定时间窗时，默认搜热库 + 最近约 12 周归档（约三个月）；人类输出会写明实际范围。`--all-archives` 才搜全部历史，`--live-only` 只查热库。
- `ingest` / `watch` 在 `archive.auto`（默认开）时，若有可归档数据会自动执行。清理请优先用 `archive`，`prune` 默认不会删除尚未归档的条目。

## 查询服务

`pulse-intel serve` 提供只读 HTTP JSON，过滤逻辑与 CLI 的 search/what 等相同（含归档）。默认 `127.0.0.1:8787`。对外监听时请加 `--token` 或环境变量 `PULSE_INTEL_TOKEN`（请求带 `Authorization: Bearer` 或 `X-API-Token`）。路由：`/health`、`/search`、`/what`、`/show`、`/items/:id`、`/sources`、`/tags`、`/stats`、`/archives`。单次 `limit` 默认 20、硬上限 200。

## 如何新增渠道（不必改代码）

1. 在 `plugins/`（或配置里的 `plugin_dir`）放一个 `.toml` 或 `.json`。参见 `plugins/README.md` 与 `plugins/example-gnews-copper.toml`。
2. 运行 `pulse-intel sources reload` 查看加载结果，或下次 `ingest` / `sources` 会自动扫描。
3. `watch` 前台周期采集时，每一轮都会重新扫描插件目录。

规则：与内置 **id 相同则插件覆盖内置**。单个文件格式错误会被跳过并打印原因，不会让整个程序退出。

内置 RSS 仍在 `src/sources/catalog.rs`；API 渠道（Yahoo / GDELT / 可选 NewsAPI、Finnhub）在代码里注册。日常扩展请优先用插件文件。

## 已接入渠道与限制

启动后执行 `pulse-intel sources --all` 看完整清单。大类包括：

- 国际通稿：BBC、卫报、半岛、France 24、德国之声、NPR、纽约时报、Sky，以及 Google News 对 Reuters / AP / AFP 的公开检索（这三家官方 RSS 已失效或拦截）
- 市场财经：CNBC、MarketWatch、Investing.com、金融时报/华尔街日报公开 RSS（正文可能需订阅）、Seeking Alpha、Yahoo Finance 行情新闻
- 能源金属：EIA、OilPrice、世界黄金协会（更新较慢），以及原油/黄金/Kitco/OPEC/IEA 的 Google News 检索
- 官方宏观：美联储、BLS、BEA、白宫、FRED 博客、欧洲央行、SEC、英格兰银行、日本银行、中国国家统计局、中国政府网
- 中文财经：多数官方 RSS 已失效，改用 Google News 对财联社、华尔街见闻、东方财富、证券时报、金十、界面、光通信、国债等的公开检索
- 可选：NewsAPI、Finnhub（需密钥，默认关闭）；EDGAR 8-K 噪音大，默认关闭

详细核对记录、放弃的端点与原因见 [SOURCES.md](SOURCES.md)。

限制：只使用公开 RSS/Atom/API，不登录、不绕过付费墙；默认只保存标题/摘要/链接，不抓正文；Google News 链接常为中转地址；GDELT 有约 5 秒一次的频率限制；部分站点偶发 403/429。

## 模型增强（可选）

`pulse-intel enrich` 调用任意 OpenAI 兼容接口（配置 `[llm]`：`enabled`、`base_url`、`model`，密钥用环境变量 `PULSE_LLM_API_KEY`，也可用 `PULSE_LLM_BASE_URL` / `PULSE_LLM_MODEL` 临时覆盖）。它批量给条目补固定词表标签（oil/gold/tech/semiconductor/optical/yields/macro）并生成一句中文摘要：

- 结果合并进原有 `tags`（关键词标签去重合并），摘要写入 `llm_summary` 并在 `show` / 导出中列出。
- 默认只处理「未模型处理且尚无标签」的条目；`--all` 包含已有标签的未处理条目，`--force` 重处理已处理过的条目。
- 失败不会影响已采集数据，也不会无限重试阻塞；下一轮 `enrich` 会继续处理。

## 机器翻译（可选）

`pulse-intel translate` 调用 MTranServer 的 `POST /translate` 接口，把外语条目的标题与摘要译成中文（默认目标 `zh-Hans`）：

- 配置 `[translate]`：`enabled`、`auto`、`base_url`、`token_env`（默认 `MT_API_TOKEN`，本地未入库的配置也可写 `token`）、`target_lang`、`default_from`、`timeout_secs`、`concurrency`、`max_chars`。
- 结果写入 `translated_title` / `translated_summary` / `translate_at`，并加入 FTS 索引，因此中文关键词也能搜到英文原文的译文。
- 默认跳过已经是目标语言的条目与已处理/已失败的条目；`--force` 可重译或重试失败条目，`--from` / `--to` 可临时覆盖语言方向。
- 启用后 `ingest` / `watch` 在采集结束时自动翻译待处理条目（`auto = true`）；翻译服务不可用不会阻塞采集，也不会丢数据。归档 JSONL 会保留译文。
- 只支持当前翻译服务已下载的语言方向；缺失方向会记录到 `translate_error`，不影响其它条目。

## 原文抓取（fetch-fulltext）

RSS 只提供摘要，且默认截到 400 字。`pulse-intel fetch-fulltext` 可按来源抓取正文纯文本并存入 `full_text`（`show` 可查看，JSON 导出也带 `full_text`）：

- `linux.do` / `idcflare.com`：Discourse 论坛，用主题 JSON `/t/topic/<id>.json` 取主帖 + 前几个回帖（自动复用插件里的前缀代理）。
- 什么值得买（`smzdm_post`）：抓文章 HTML，抽取 `detail-article` / `article_content` 正文容器；直连遇验证码时自动换配置前缀再试。
- 其他来源暂标记为不支持，以后可按来源类型扩展提取器。
- 失败/不支持的条目不阻塞其它条目；`--force` 可重试。

## 测试

```bash
cargo test
```

单元测试不访问网络。真实采集请自行 `pulse-intel ingest`。

## 发布与流水线

推送到 `main` 或打开 Pull Request 时，GitHub Actions 会运行 `cargo test --locked` 与 clippy。

打 `v*` 标签（例如 `v0.1.0`）会触发打包流水线，生成以下平台的发布包并挂到 [GitHub Release](https://github.com/zf-lxx/pulse-intel/releases)：

- `x86_64-unknown-linux-gnu`、`x86_64-unknown-linux-musl`、`aarch64-unknown-linux-gnu`
- `x86_64-pc-windows-msvc`
- `aarch64-apple-darwin`、`x86_64-apple-darwin`

也可在 Actions 里手动运行 `Release` 工作流，只上传构建产物、不创建 Release。使用 skill 见 [SKILL.md](SKILL.md)。
