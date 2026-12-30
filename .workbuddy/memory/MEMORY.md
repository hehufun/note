# Project Memory — note (网页记事本 PWA)

## 部署与目标
- 通过 GitHub Pages 托管，自定义域名见 `CNAME`（`note.hehu.fun`，**根域**，非 `/note/` 子路径）。
- 腾讯云 COS 也走根域。两者皆根域 → 笔记 key（`note-hehu-fun-` + hash 路径）完全一致，内容互通。
- **全 hash 路由（统一）**：本地 `file://` 与线上 `http(s)` 都走 `#/foo/bar`，不再区分。原因：hash 是唯一「不发给服务器、可在 file:// 下用」的客户端路由符；真实 pathname 在 file:// 下无法映射、且 GitHub 子路径会重复前缀。
- **真实路径 → hash 统一（双路兜底）**：`/foo/bar` 这类无 `#` 的真实路径，无论走哪条链路最终都统一成 `#/foo/bar`：
  - 冷启动（SW 未装）：GitHub 404 → `404.html` 重定向 `location.replace('/#' + location.pathname + location.search)`。
  - 暖路径（SW 已装 / COS 404→index 返回 index.html）：`index.html` 顶部**自举重定向**——若 `location.pathname` 为非根真实路径（`/`/`/index.html`/`/404.html` 除外且当前无 hash），则 `location.replace('/#' + pathname)` 并跳过初始化。`index.html` 不自举则 SW 返回 index.html 时读到空 hash 会落到根笔记。
- 笔记内容存 `localStorage`，key 前缀 `note-hehu-fun-` + 解码后 hash 路径。

## 图标约定（来自 appstore-images.zip）
- 根目录只放三档图标即可满足 PWA + Apple：
  - `icon.svg`（any，可缩放，主图标）、`icon-192.png`、`icon-512.png`（manifest 引用）
  - `apple-touch-icon.png`（iOS 用，180px PNG；iOS 不支持 SVG 的 apple-touch-icon）
- 新平台尺寸从 `appstore-images.zip` 对应子目录（android/ios/windows）抽，不要为每个尺寸单独在 manifest 写一大串。

## 语言中立铁律
- 全部界面文字用 emoji，不要出现任何自然语言文字（含中文「本地」等）。
- 状态/提示一律 emoji：💾 saved、✍️ typing、🔄 loading、✅ 复制成功、📄 file 模式 host 占位。
- 用户明确：emoji 是为了语言中立，不要去掉 emoji 换成文字。

## file:// 链接
- 复制出的完整链接统一为 `file://` + pathname + `#` + path → `file:///C:/.../index.html#/foo/bar`，点击可直接导航（file:// 的 origin 是 `file://`，拼出三斜杠）。
- 线上同样结构：`origin + pathname + '#' + path`。

## 同路径多实例同步
- 窗口失焦（`blur`）或隐藏（`visibilitychange:hidden`）→ 立即 `saveNow()` 落盘。
- 获得焦点（`focus`）或可见（`visibilitychange:visible`）→ `load()` 重新载入，保证同路径的多个标签页/窗口内容一致。
- 侧贴并排不会实时同步（仅随焦点切换同步），符合需求；如需实时可加 `storage` 事件监听（未做）。

## 云端同步（Cloud Sync）规划
- 目标：通过状态圆点 ⚫ 点击触发同步面板，输入自定义同步 ID，同一 ID 可跨设备共享笔记内容。
- 后端：Cloudflare Worker + KV，两个端点：
  - `PUT /api/sync/:id` — 接收 gzip 压缩后的 raw bytes，写入 KV。
  - `GET /api/sync/:id` — 从 KV 读取 raw bytes 返回。
- 前端压缩：浏览器原生 `CompressionStream('gzip')` / `DecompressionStream('gzip')`，零外部依赖。
- 无加密、无鉴权——ID 即钥匙，用户自行选择复杂度防碰撞。
- CF 免费额度：100K 请求/天、1GB KV 存储，个人笔记绰绰有余。
- 同步 ID 存 `localStorage` key `note-hehu-fun-cloud-sync-id`，下次点击自动回填。
- **当前状态：前端 UI 已实现，Worker 已部署，最终 API 地址待确认。**

## Cloud Sync 完成状态
- **Worker 地址**: `https://note-sync.hehufun.workers.dev`
- **KV Namespace ID**: `2cc26af505fd432886b6e4c575d16fa8`
- **API 方案B**：`PUT/GET /{sid}?p={path}`，KV key = `sid + "::" + pagePath`
- syncId 和 pagePath 各自 `encodeURIComponent` 独立传输，支持任意字符（含 `/`、中文、emoji）
- Worker 端 `decodeURIComponent` 还原后以 `::` 分隔拼接为 KV key，防止碰撞
- wrangler 配置位于 `worker/` 子目录（`note` 仓库内）

## 已知问题
- **国内网络访问 CF Workers 不稳定**：上传/下载操作在国内网络下可能超时失败（`ERR_CONNECTION_TIMED_OUT`）。Cloudflare Workers 的 global network 在国内没有直连节点，依赖动态路由，有时快有时连不上。暂无完美解决方案，可考虑：
  - 使用国内云厂商的边缘函数替代（如腾讯云 SCF、阿里云 FC）
  - 或接受间歇性不可用，仅在网络通畅时使用同步功能

## 2026-12-17 精简与自动同步改造
- 交互改为无按钮：移除底部 ⬆️/⬇️ 与顶部状态图标 💾；底部只留 时钟 + 状态圆点 + 同步 ID（根页隐藏同步 ID）。圆点仅两态：绿=正常，红=本地或云端失败（同步中绿点脉冲）。
- 根路径 `/` 纯本地：`canSync()` 要求 `cur !== "/"`，不发任何云端请求；非根且设置同步 ID 时自动同步。
- 自动同步：输入 1.2s 防抖 PUT；打开/切页/focus/online 时若无本地未上传改动先 GET 拉取（远端优先），有 dirty 标记（`note-hehu-fun-dirty::<path>`）则 PUT 本地；请求超时 8s，失败红点并指数退避重试（3s→60s，online 立即重试）；切页/失焦/隐藏前刷出未保存内容并发起离开页上传。
- 本地保存新增 `unsaved` 内存标记：仅本标签有未落盘输入时才在 blur/beforeunload 写入 localStorage，避免陈旧标签覆盖其他标签的新内容。
- 后端切换 `?api=cf|eo`（localStorage `note-hehu-fun-sync-api`）；`APIS = { cf: workers.dev, eo: "/api/sync" }`。
- 页面精简：index.html ~26KB → 18.9KB（gzip 5.3KB），CSS 6.7KB → 3.4KB。
- SW：跳过所有跨域请求与 `/api/sync`，不再缓存同步 API 响应；缓存名 `note-v2.4`。
- 国内替代调研结论：首选腾讯云 EdgeOne Makers Functions + KV（免费 300 万次/月、KV 1GB、大陆节点；含大陆加速需自定义域名 ICP 备案，无备案选全球不含大陆）；已加 `functions/api/sync/[[default]].js`（KV key 用 hex 编码）与 `edgeone-deploy.md`。备选：CloudBase（3000 点/月、PG 强一致但偏重）、阿里云 ESA（免费额度少）、自建 VPS/NAS+frp。

## 2026-12-17 二次精简（当前形态）
- 界面仅剩：顶部 `host/#/` + 路径输入 + 右上角状态圆点；中间 textarea；底部无 footer。同步 ID、锁定按钮、底部时钟全部删除。
- 状态圆点：绿=正常 / 脉冲=同步中 / 红=本地或云端失败；`title` = 当前时间（每秒 `toLocaleString()`）；点击切换 dark/light 主题。
- 主题：CSS 用原生系统色（`color-scheme:light dark` + `Canvas`/`CanvasText`/`GrayText`），无自定义色板、无 CSS 变量；编辑器四边热区 `.edge.t/.b/.l/.r`（z-index 5，伸出卡片外 6~8px，`mousedown` preventDefault 保焦点，hover 用 `::before` 亮 Highlight 蓝线）：t 回顶、b 到底、l 切 `.wrap.nohl`（隐藏行号+左侧 padding 56→18、lines margin-left 18、左侧热区缩到 24px）、r 调 `dot.click()` 切主题；已去掉旧左侧装订竖线。编辑器为 VSCode 式行号卡片：三层叠放 `.wrap`（卡片背景/阴影/竖线，:focus-within 加深）+ `.lines`（视觉行横线，mirror 测量 scrollHeight/30 生成 `<i>`，随 scroll translateY）+ `pre.hl` overlay（按 `\n` split 成 `.line`，逻辑行号由 CSS `counter-reset:ln` + `.line::before{counter-increment:ln;content:counter(ln)}` 生成，左 -56px 宽 42 右对齐、`12px/30px ui-monospace, Cascadia Mono, SF Mono, Consolas, Menlo, monospace` 36% 色 tabular-nums；空格由 JS 替换为 `<span class="ws">·</span>` 30% 色）+ `textarea#note-editor`（文字 `color:transparent;caret-color:FieldText`，透明层负责光标/选区，IME composition 时加 `.comp` 使文字临时可见）；编辑区字体栈 `font:14px/30px "Sarasa Mono SC","Sarasa Term SC","Noto Sans Mono CJK SC",Consolas,"SF Mono",Menlo,"Microsoft YaHei","PingFang SC",monospace`（`.hl`/`#note-editor`/`.m` 三处同步；未装 Sarasa 时英文 Consolas 7.70px 等宽、中文回退微软雅黑 14px）+ `.fade.t/.b`（高 54px，linear-gradient(Field,transparent)，纯 CSS；`.fade.t`/`.fade.b` 默认 opacity:0，`scrollSync` 按 `scrollTop>0` 切 `.scrolled`、按 `scrollTop+clientHeight<scrollHeight-1` 切 `.more`，对应顶/底渐隐显示（首行/末行不显示）；横线 `.lines i` 只画正文列 `margin:0 18px 0 56px`、`CanvasText 6%`，`.lines .in` 左右 mask 渐隐）。JS：`renderText()`/`scrollSync()`/`paint()`，paint 在 load/input/远端拉取/compositionend/ResizeObserver 调用；hidden mirror width=clientWidth-56-18 测量视觉行数；hl.scrollTop 与 linesIn translateY 同步。行号字体/颜色/宽度只改 CSS `.hl .line::before`，空格点改 `.hl .ws`
- 无同步 ID：`SID` 常量也已删除，接口为 `<base>?p=<encodeURIComponent(path)>`（CF `https://note-sync.hehufun.workers.dev?p=...`，EO `/api/sync?p=...`）；KV key = path（EO 侧 `hexKey(path)`）。CF 已部署旧 Worker 对无 sid 请求会落到 key `::path` 仍可用，重新 `wrangler deploy` 后 key = `path`；旧 key 数据首次打开由本地自动重传。`fullUrl()` 只拼 `origin+pathname+#path`；keyPath 只剥离 `?api=`（用于切后端），不再剥离 `?id=`。无 `fallbackCopy`（剪贴板失败 toast ❌）；`localErr`/`cloudErr` 合并为单一 `err`。
- 双后端保留：`APIS = { cf, eo:"/api/sync" }`，默认 cf，`?api=eo|cf` 切换并存 `note-hehu-fun-sync-api`。
- 体积：index.html 16.4KB（gzip 4.9KB），CSS 2.7KB，JS 12.4KB。

## 打字特效（typing-fx-demo）铁律
- **每次改进必须升版本号**：任何功能、交互或视觉改动后，必须同步升 `typing-fx-demo/Cargo.toml` 的 `version`，并对应更新产物名 `target/release/打字特效 X.Y.exe` 与界面里的 `APP_VERSION`（`VX.Y`）。禁止复用旧版本号覆盖交付，方便判断改动是否生效。

