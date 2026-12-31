// Served at /_chy/sw.js for apps with a web manifest. Shows the offline page
// when there is no connection. Everything comes from the network first, so a
// new version of the app shows at once.
const CACHE = "chy-VERSION";
const OFFLINE = "/_chy/offline";
const DAY = 86400000;

async function saveOffline() {
  const cache = await caches.open(CACHE);
  // Without cookies: the page is the same for everybody.
  const res = await fetch(OFFLINE, { credentials: "omit", cache: "reload" });
  if (!res.ok) return;
  const html = await res.clone().text();
  const headers = new Headers(res.headers);
  headers.set("x-chy-saved", String(Date.now()));
  await cache.put(OFFLINE, new Response(html, { headers }));
  const styles = [...html.matchAll(/<link\b[^>]*>/gi)].filter(([tag]) => /rel=["']?stylesheet/i.test(tag)).map(([tag]) => /href=["']([^"']+)/i.exec(tag));
  for (const found of styles) {
    if (found) await cache.add(new URL(found[1], self.location.origin)).catch(() => {});
  }
}

self.addEventListener("install", (event) => {
  self.skipWaiting();
  event.waitUntil(saveOffline());
});

self.addEventListener("activate", (event) => {
  event.waitUntil(
    (async () => {
      for (const name of await caches.keys()) if (name.startsWith("chy-") && name !== CACHE) await caches.delete(name);
      await self.clients.claim();
    })(),
  );
});

async function page(event) {
  try {
    const res = await fetch(event.request);
    event.waitUntil(
      (async () => {
        const saved = await caches.match(OFFLINE);
        if (!saved || Date.now() - Number(saved.headers.get("x-chy-saved")) > DAY) await saveOffline();
      })().catch(() => {}),
    );
    return res;
  } catch (e) {
    const saved = await caches.match(OFFLINE);
    if (saved) return saved;
    throw e;
  }
}

const versioned = (request) => /^\?v=[^&]*$/.test(new URL(request.url).search);

// A changed file gets a new `?v=`: its older copies are not needed again.
async function keep(request, res) {
  const cache = await caches.open(CACHE);
  await cache.put(request, res);
  if (!versioned(request)) return;
  for (const old of await cache.keys(request, { ignoreSearch: true })) {
    if (old.url !== request.url && versioned(old)) await cache.delete(old);
  }
}

async function asset(event) {
  const { request } = event;
  try {
    const res = await fetch(request);
    if (res.ok) event.waitUntil(keep(request, res.clone()).catch(() => {}));
    return res;
  } catch (e) {
    // A saved page may still ask for the version before.
    const saved = (await caches.match(request)) || (versioned(request) && (await caches.match(request, { ignoreSearch: true })));
    if (saved) return saved;
    throw e;
  }
}

self.addEventListener("fetch", (event) => {
  const { request } = event;
  if (request.method !== "GET" || new URL(request.url).origin !== self.location.origin) return;
  if (request.mode === "navigate") event.respondWith(page(event));
  else if (["style", "script", "font"].includes(request.destination)) event.respondWith(asset(event));
});
