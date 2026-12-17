# 云端同步部署（Cloudflare Worker + KV）

前端默认后端为 `cf`，可通过 `?api=eo` 切换到 EdgeOne（见 `edgeone-deploy.md`）。

## 接口契约

```
PUT/GET https://note-sync.hehufun.workers.dev/?p=<encodeURIComponent(path)>
```

- 只有页面路径 `p`，无同步 ID；KV key = `path`（EdgeOne 版本同样契约，key 转 hex）
- 请求/响应体为 gzip 原始字节，单条压缩后上限 1 MiB
- 无鉴权、无加密，路径即 key

## 部署 / 更新

```bash
cd worker
npx wrangler deploy
```

- 配置在 `worker/wrangler.toml`（KV 绑定名 `SYNC`，namespace ID 已填）
- 源文件 `worker/src/index.js`，说明见 `worker/README.md`

## 契约变更后的数据

旧版 Worker / 前端用 `{sid}?p=`，KV key 为 `{sid}::{path}`；现改为 key = `path`。
打开页面时 GET 404 会自动把本地内容 PUT 到新 key，旧 key 成为孤立数据（不影响使用）。
