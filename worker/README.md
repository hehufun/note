# note-sync Worker

Cloudflare Worker 为 📝 note PWA 提供云端同步后端。

## API

```
PUT  /?p={pagePath}  上传笔记（gzip 压缩）
GET  /?p={pagePath}  下载笔记
```

- `pagePath` — 页面路径（任意 Unicode，含 `/`），经 query `?p=` 传递
- KV key = `pagePath`

## 部署

```bash
cd worker/
npx wrangler deploy
```

## 配置

`wrangler.toml` 中的 KV namespace ID 在首次部署前需创建：

```bash
npx wrangler kv namespace create SYNC
# 把输出 ID 填入 wrangler.toml
```

## 前端对接

`index.html` 中 `APIS = { cf: "https://note-sync.hehufun.workers.dev", eo: "/api/sync" }`，
上传/下载为自动同步，压缩走浏览器原生 `CompressionStream('gzip')`。

## 安全

- 无鉴权，路径即 key（不可猜程度取决于路径命名）
- 无加密，gzip 仅压缩
