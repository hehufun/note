# 国内同步后端（EdgeOne Makers + KV）

前端已内置双后端：`?api=cf`（Cloudflare，默认）/ `?api=eo`（`/api/sync`，同源 EdgeOne）。
切换结果存 `localStorage["note-hehu-fun-sync-api"]`。

## 部署

1. 腾讯云 EdgeOne Makers 控制台 → 创建项目 → 导入本仓库（仓库根目录即站点根目录，`functions/` 自动成为边缘函数）。
2. 加速区域：
   - 含中国大陆：自定义域名必须完成 ICP 备案（`note.hehu.fun` 若已备案直接选）；
   - 无备案域名：选「全球可用区（不含中国大陆）」，绑定自定义域名后大陆可访问（走境外节点）。
   - 默认 `*.edgeone.dev` 项目域名在大陆仅能通过 3 小时有效的预览链接访问，不能长期当 API 域名。
3. 存储 → KV → 申请开通 → 创建命名空间 → 在项目「KV 存储」中绑定，变量名填 `KV`。
4. 项目「域名管理」绑定自定义域名（如 `note.hehu.fun` 或 `sync.hehu.fun`）。
5. 切换前端到 EdgeOne 后端：
   - 站点与函数同域（整站迁到 EdgeOne）：打开 `https://note.hehu.fun/?api=eo` 一次即可；
   - API 在别的域名：改 `index.html` 里 `APIS.eo` 为 `https://<域名>/api/sync`，再访问 `?api=eo`。
   - 想回退：访问 `?api=cf`。

## 接口

与 CF Worker 相同的调用契约，仅前缀不同：

```
PUT/GET https://<domain>/api/sync?p=<encodeURIComponent(path)>
```

- 请求/响应体均为 gzip 后的原始字节，单条压缩后上限 1 MiB；
- 无同步 ID：只有一个同步空间，KV key = path（EdgeOne KV 只允许字母数字下划线，函数内部转成 hex）；
- 无鉴权，路径即 key；
- 免费版额度：Edge Functions 300 万次/月、KV 1 GB、单值 1 MiB；
- KV 为最终一致（跨节点最长约 60 秒可见），同一设备连续读写通常命中同节点缓存。

## 注意

- 原 CF KV 数据不会自动迁移到 EdgeOne KV；切换后端后首次打开会自动把本地内容上传到新后端（GET 404 → PUT 本地），其他设备再从新后端拉取。
- 不要同时让不同设备用不同后端（`?api=eo` / `?api=cf` 各存各的）。
