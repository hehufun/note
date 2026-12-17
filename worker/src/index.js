function corsify(resp) {
  var headers = new Headers(resp.headers);
  headers.set("Access-Control-Allow-Origin", "*");
  headers.set("Access-Control-Allow-Methods", "GET, PUT, OPTIONS");
  headers.set("Access-Control-Allow-Headers", "Content-Type");
  return new Response(resp.body, {
    status: resp.status,
    statusText: resp.statusText,
    headers: headers,
  });
}

export default {
  async fetch(request, env) {
    // CORS preflight
    if (request.method === "OPTIONS") {
      return corsify(new Response(null, { status: 204 }));
    }

    const url = new URL(request.url);
    const pagePath = url.searchParams.get("p");

    if (pagePath === null) {
      return corsify(new Response("missing path", { status: 400 }));
    }

    const key = pagePath;

    if (request.method === "PUT") {
      const body = await request.arrayBuffer();
      const MAX_BYTES = 1024 * 1024; // 压缩后单条上限 1 MiB
      if (body.byteLength > MAX_BYTES) {
        return corsify(new Response("payload too large (max 1 MiB)", { status: 413 }));
      }
      await env.SYNC.put(key, body);
      return corsify(new Response("ok", { status: 200 }));
    }

    if (request.method === "GET") {
      const data = await env.SYNC.get(key, "arrayBuffer");
      if (!data) {
        return corsify(new Response("not found", { status: 404 }));
      }
      return corsify(
        new Response(data, {
          status: 200,
          headers: { "Content-Type": "application/octet-stream" },
        }),
      );
    }

    return corsify(new Response("method not allowed", { status: 405 }));
  },
};
