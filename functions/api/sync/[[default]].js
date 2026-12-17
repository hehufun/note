// EdgeOne Makers Edge Function: GET/PUT /api/sync?p=:path
// Deploy: import this repo to EdgeOne Makers, bind a KV namespace
// to the project with the variable name "KV".
const CORS = {
  "Access-Control-Allow-Origin": "*",
  "Access-Control-Allow-Methods": "GET, PUT, OPTIONS",
  "Access-Control-Allow-Headers": "Content-Type",
};

// EdgeOne KV keys only allow letters, digits and underscore, <= 512 B.
function hexKey(str) {
  const bytes = new TextEncoder().encode(str);
  let out = "";
  for (let i = 0; i < bytes.length; i++) {
    out += bytes[i].toString(16).padStart(2, "0");
  }
  return out;
}

function reply(body, status, extra) {
  return new Response(body, {
    status,
    headers: Object.assign({}, CORS, extra || {}),
  });
}

export async function onRequest(context) {
  const { request, env } = context;
  if (request.method === "OPTIONS") return reply(null, 204);

  const kv = (env && env.KV) || (typeof KV !== "undefined" ? KV : null);
  if (!kv) return reply("KV not bound", 500);

  const url = new URL(request.url);
  const p = url.searchParams.get("p");
  if (p === null) return reply("missing path", 400);

  const key = hexKey(p);

  if (request.method === "PUT") {
    const body = await request.arrayBuffer();
    if (body.byteLength > 1024 * 1024) {
      return reply("payload too large (max 1 MiB)", 413);
    }
    await kv.put(key, body);
    return reply("ok", 200);
  }

  if (request.method === "GET") {
    const data = await kv.get(key, { type: "arrayBuffer" });
    if (!data) return reply("not found", 404);
    return reply(data, 200, { "Content-Type": "application/octet-stream" });
  }

  return reply("method not allowed", 405);
}
