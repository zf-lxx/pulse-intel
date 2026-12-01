# 渠道插件格式

新增渠道只需在本目录（或配置里的 `plugin_dir`）放入 `.toml` 或 `.json`，然后运行：

```bash
pulse-intel sources reload
pulse-intel sources
```

不必修改 Rust 代码，也不必重新编译。与内置渠道 **id 相同时，插件覆盖内置**。

## 单渠道（推荐一个文件一个源）

```toml
id = "my_source"          # 必填，字母开头，可含数字 . _ -
name = "我的渠道"          # 必填，显示名，查询时也可用
type = "rss"              # 必填：rss / atom / feed / google_news
endpoint = "https://example.com/feed.xml"  # rss/atom/feed 必填
category = "markets"      # 可选，见下表，默认 aggregate
language = "zh"           # 可选，默认 en
enabled = true            # 可选，默认 true
notes = "备注"
tags = ["oil", "gold"]    # 可选，默认标签
timezone = "Asia/Shanghai"  # 可选，无时区时间戳的假设时区
timeout_secs = 20         # 可选
# [headers]
# Accept = "application/rss+xml"
```

`google_news` 也可写 `query = "原油 when:1d"`，不必手写完整 URL。可选 `hl` / `gl` / `ceid`。`language = "zh"` 时默认 `hl=zh-CN`、`gl=CN`、`ceid=CN:zh-Hans`（用 `gl=US` 会经常拿到英文标题）。

## 同一文件写多个

```toml
[[plugin]]
id = "one"
name = "渠道一"
type = "rss"
endpoint = "https://example.com/a.xml"

[[plugin]]
id = "two"
name = "渠道二"
type = "google_news"
query = "gold when:1d"
```

JSON 同样支持单个对象，或 `{ "plugin": [ ... ] }`。

分类可选：international / markets / energy / official / chinese / aggregate / exchange（也可用中文如「市场财经」）。
