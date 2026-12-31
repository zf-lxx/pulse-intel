---
name: pulse-intel
description: 使用 pulse-intel 采集或检索公开新闻、回答「刚刚发生了什么」、添加插件源、启动只读查询服务，或处理周归档时使用。
---

# pulse-intel

面向「刚刚发生了什么」的公开信息收集与检索 CLI。先 `ingest` 采集，再 `search` / `what` 查询。只使用公开 RSS / Atom / API，不登录、不绕过付费墙，默认只保存标题、摘要和链接。

## 构建与配置

需要 Rust 1.85+。在仓库根目录：

```bash
cargo build --release
# 二进制在 target/release/pulse-intel
# 也可从 GitHub Releases 下载对应平台的打包文件
```

把 `pulse.toml.example` 复制为 `pulse.toml` 后按需修改。`pulse.toml`、密钥和数据库不要提交进仓库。

- 需要密钥的渠道只用环境变量：`NEWSAPI_KEY`、`FINNHUB_API_KEY`。对外提供 `serve` 时用 `PULSE_INTEL_TOKEN` 或 `--token`，不要把 token 写进配置文件。
- 时间一律按东八区北京时间解释与展示，输出会标注「亚洲/上海 (UTC+8)」。库内时间存 UTC。`today` / `昨天` / 日期按北京日历。

## 采集

```bash
pulse-intel sources              # 列出渠道（id、名称、分类、启用状态）
pulse-intel ingest               # 采集所有已启用源
pulse-intel ingest --source oilprice
pulse-intel watch --interval 15m # 前台周期采集；插件目录变化会热加载
```

`--source` / `--channel` 可重复或逗号分隔，接受渠道 id 或显示名。

## 检索

中文检索会自动拆无空格句子，并把常见中英别名当作同一概念（如「深度求索」与 DeepSeek，「昇腾」与 Ascend）。组内任一写法命中即可。

```bash
pulse-intel search 油价 --source oilprice
pulse-intel search 深度求索 --since 10h
pulse-intel search --tag oil --since "2026-12-01 14:00" --until "2026-12-01 16:30"
pulse-intel what --topic gold --hours 24
pulse-intel show 42
```

`--since` / `--until`（别名 `--from` / `--to`）精度到分钟，例如 `15m`、`24h`、`today`、`昨天`、`14:00`、`2026-12-01 14:00`。`--hours` 是从现在往前 N 小时；若同时给了 since/until，以 since/until 为准。

`--lang zh` / `--lang en` 可按语言过滤。`--json` / `--csv` / `--md` 可改输出格式。每条结果都带出处：渠道名、标题、时间、URL（Google News 条目的链接常为中转地址）。

中文 Google News 插件应使用 `language = "zh"`（默认 `hl=zh-CN`、`gl=CN`、`ceid=CN:zh-Hans`）。写成 `gl=US` 时标题经常变成英文。

## 机器翻译（可选）

配置 `[translate]`（`enabled=true`、`base_url`、令牌用环境变量 `MT_API_TOKEN` 或本地未入库的 `token`）后：

```bash
pulse-intel translate --dry-run
pulse-intel translate --limit 50
pulse-intel translate --force --source cnbc_business
```

- 标题/摘要译文写入 `translated_title` / `translated_summary`（并进 FTS，中文可搜英文条目的译文）；默认跳过中文条目。
- `auto=true` 时 `ingest` / `watch` 结束后自动翻译；失败只记 `translate_error`，不影响采集。
- `--from` / `--to` 可覆盖方向（默认目标 `zh-Hans`，语言按条目 `language` 自动判断）。
- 支持 MTranServer（`POST /translate`），例如 `https://mt.zhufu.de5.net`。

## 归档

热库默认只保留最近 7 个北京日历天，更旧数据按 ISO 周压到 `archives/items-YYYY-Www.jsonl.zst`（带 sidecar 索引）。压缩不是删除，查询会自动合并。

- 指定 `--since` / `--until` 时，只打开与时间窗相交的周切片。
- 未指定时间窗时，默认搜热库 + 最近约 12 周；`--all-archives` 搜全部历史，`--live-only` 只查热库。
- `ingest` / `watch` 在 `archive.auto`（默认开）时可能自动归档。清理优先用 `archive`；`prune` 默认不会删除尚未归档的条目。

```bash
pulse-intel archive --dry-run
pulse-intel archive
pulse-intel archive list
```

## 查询服务

`pulse-intel serve` 提供只读 HTTP JSON，过滤逻辑与 CLI 相同（含归档）。默认绑定 `127.0.0.1:8787`。对外监听时必须加 token。

```bash
pulse-intel serve --bind 127.0.0.1:8787
pulse-intel serve --bind 0.0.0.0:8787 --token "$PULSE_INTEL_TOKEN"
curl 'http://127.0.0.1:8787/health'
curl 'http://127.0.0.1:8787/search?q=深度求索&since=10h'
```

路由：`/health`、`/search`、`/what`、`/show`、`/items/:id`、`/sources`、`/tags`、`/stats`、`/archives`。`/health` 无需 token。单次 `limit` 默认 20、硬上限 200。请求带 `Authorization: Bearer` 或 `X-API-Token`。

## 添加渠道（不必改代码）

在 `plugins/`（或配置里的 `plugin_dir`）放 `.toml` 或 `.json`，然后 `pulse-intel sources reload`。与内置 **id 相同则插件覆盖内置**。单个文件格式错误会被跳过并打印原因。格式见仓库 `plugins/README.md`。

支持的插件类型：`rss` / `atom` / `feed`（要 `endpoint`）、`google_news`（要 `query`）。不要添加需要登录或违反站点条款的抓取。微博热搜若无官方授权/付费 API 密钥，不要去刮第三方榜单页。

日常扩展优先用插件文件；内置 RSS 在 `src/sources/catalog.rs`。

## 发布打包

推到 `main` 会跑测试。打 `v*` 标签（或手动触发 Release 工作流）会为 Linux gnu/musl/aarch64、Windows x64、macOS Intel/Apple Silicon 交叉编译并打包；打标签时还会挂到 GitHub Release。
