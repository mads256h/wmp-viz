// A service worker that makes the page cross-origin isolated, so it may share
// memory with workers (the threaded build, wasm.js). That takes two response
// headers, which GitHub Pages cannot send: this adds them to every response it
// serves (the page loads only from its own origin). main.js registers it and
// reloads once, the first time, so the page is served through it.
self.addEventListener("install", () => self.skipWaiting());
self.addEventListener("activate", (e) => e.waitUntil(self.clients.claim()));
self.addEventListener("fetch", (e) => {
  const r = e.request;
  if (r.cache === "only-if-cached" && r.mode !== "same-origin") return;
  e.respondWith(
    fetch(r).then((res) => {
      if (res.status === 0) return res;
      const headers = new Headers(res.headers);
      headers.set("Cross-Origin-Opener-Policy", "same-origin");
      headers.set("Cross-Origin-Embedder-Policy", "require-corp");
      return new Response(res.body, { status: res.status, statusText: res.statusText, headers });
    }),
  );
});
