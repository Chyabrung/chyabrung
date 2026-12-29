// Served at /_chy/app.js. Starts the Rust scripts of views, and moves between
// pages without a full page load: links and forms are fetched, and the content
// of the body is replaced.
(() => {
  const root = document.documentElement;

  // ---- Rust scripts ----
  let rust = null;
  async function startRust(nodes) {
    const names = new Set();
    let version = "0";
    for (const node of nodes) {
      if (node.nodeType !== Node.ELEMENT_NODE) continue;
      for (const tag of [node, ...node.querySelectorAll("[data-rust]")]) {
        if (!tag.dataset || !tag.dataset.rust) continue;
        names.add(tag.dataset.rust);
        version = tag.dataset.v;
      }
    }
    if (!names.size) return;
    const page = window.__chyPage;
    rust ||= import(`/_chy/rust/scripts.js?v=${version}`).then(async (mod) => {
      await mod.default({ module_or_path: `/_chy/rust/scripts_bg.wasm?v=${version}` });
      return mod;
    });
    let mod;
    try {
      mod = await rust;
    } catch (e) {
      return console.error("The Rust scripts are not built. Run `chy dev` or `chy build`.", e);
    }
    if (page !== window.__chyPage) return;
    for (const name of names) {
      if (mod[name]) mod[name]();
      else console.error("A Rust script of this page is not in the build. Fix the errors `chy dev` shows, or run `chy build`.");
    }
  }

  const loaded = () => document.dispatchEvent(new CustomEvent("chy:load", { detail: { url: location.href } }));

  window.__chyPage = 1;
  startRust([document.body]);
  loaded();

  // ---- replacing content ----

  // The server marks the content of the body with comments; our own script
  // tags come after it.
  function content(doc) {
    const nodes = [...doc.body.childNodes].filter((n) => n.nodeType === Node.COMMENT_NODE);
    const start = nodes.find((n) => n.data === "chy:body");
    const end = nodes.findLast((n) => n.data === "chy:end");
    return start && end ? { start, end } : null;
  }

  // Parsed scripts do not run; copies do.
  function runScripts(nodes) {
    for (const node of nodes) {
      if (node.nodeType !== Node.ELEMENT_NODE) continue;
      const scripts = node.matches("script") ? [node] : node.querySelectorAll("script");
      for (const old of scripts) {
        const copy = document.createElement("script");
        for (const a of old.attributes) copy.setAttribute(a.name, a.value);
        copy.textContent = old.textContent;
        old.replaceWith(copy);
      }
    }
  }

  // Pages can use another layout: its body class comes along, and styles or
  // scripts that are not loaded yet need a normal page load.
  let bodyClass = document.body.className;
  const assets = (doc) =>
    [...doc.head.querySelectorAll("link[rel=stylesheet], script[src]")].map((el) => el.getAttribute("href") || el.getAttribute("src"));
  function sameAssets(doc) {
    const now = assets(document);
    return assets(doc).every((url) => now.includes(url));
  }

  function show(doc) {
    window.__chyPage++;
    const { start, end } = content(document);
    while (start.nextSibling !== end) start.nextSibling.remove();
    const next = content(doc);
    const added = [];
    while (next.start.nextSibling !== next.end) {
      const node = document.adoptNode(next.start.nextSibling);
      end.before(node);
      added.push(node);
    }
    document.title = doc.title;
    if (doc.body.className !== bodyClass) document.body.className = bodyClass = doc.body.className;
    const metas = "meta[name]:not([name=viewport])";
    document.head.querySelectorAll(metas).forEach((m) => m.remove());
    document.head.append(...doc.head.querySelectorAll(metas));
    return added;
  }

  const parse = (html) => new DOMParser().parseFromString(html, "text/html");
  const isOurs = (doc) => content(doc) && sameAssets(doc);

  // ---- history and scrolling ----
  let id = (history.state && history.state.chy) || newId();
  let here = location.pathname + location.search;
  let scrolls = {};
  try {
    scrolls = JSON.parse(sessionStorage.getItem("chy:scroll")) || {};
  } catch (_) {}
  function newId() {
    return Math.random().toString(36).slice(2);
  }
  const saveScroll = () => (scrolls[id] = [scrollX, scrollY]);
  history.scrollRestoration = "manual";
  history.replaceState({ ...history.state, chy: id }, "");
  if (scrolls[id] && !location.hash) scrollTo(...scrolls[id]);
  addEventListener("pagehide", () => {
    saveScroll();
    try {
      sessionStorage.setItem("chy:scroll", JSON.stringify(scrolls));
    } catch (_) {}
  });

  function setUrl(url, replace) {
    if (!replace) id = newId();
    history[replace ? "replaceState" : "pushState"]({ chy: id }, "", url);
    here = location.pathname + location.search;
  }

  function hashTarget(url) {
    const name = decodeURIComponent(url.hash.slice(1));
    return name ? document.getElementById(name) || document.getElementsByName(name)[0] : null;
  }

  // Screen readers do not notice replaced content, so say the new title.
  const status = document.createElement("div");
  status.setAttribute("role", "status");
  const hidden = "position:absolute;width:1px;height:1px;overflow:hidden;clip-path:inset(50%)";
  status.style.cssText = hidden;
  document.body.append(status);

  // ---- visiting ----
  let visits = 0;
  let abort = null;

  // options: body (a POST), back (from the history), form (that was submitted),
  // keep (the scroll position)
  async function visit(url, options = {}) {
    const visitId = ++visits;
    const stale = () => visitId !== visits;
    const isPost = options.body !== undefined;
    if (abort) abort.abort();
    const controller = new AbortController();
    // A submitted form is never cancelled half-way.
    abort = isPost ? null : controller;
    if (!options.back) saveScroll();
    root.toggleAttribute("data-loading", true);
    status.style.cssText = hidden;
    status.textContent = "";

    try {
      const res = await fetch(url, {
        method: isPost ? "POST" : "GET",
        body: options.body,
        headers: { accept: "text/html", "x-chy-nav": "1" },
        signal: controller.signal,
      });
      const target = res.headers.get("x-chy-location");
      if (target) {
        const next = new URL(target, res.url);
        if (stale()) return;
        if (next.origin !== location.origin) return location.assign(next);
        return await visit(next, { form: options.form });
      }
      const finalUrl = new URL(isPost && !res.redirected ? location.href : res.url);
      if (!isPost || res.redirected) finalUrl.hash = finalUrl.hash || new URL(url).hash;

      const isHtml = (res.headers.get("content-type") || "").startsWith("text/html");
      if (!isHtml) {
        if (isPost) return await showOther(res);
        controller.abort();
        return location.assign(url);
      }

      const html = await res.text();
      if (stale()) return;
      const doc = parse(html);
      if (!isOurs(doc)) {
        if (!isPost) return location.assign(finalUrl);
        document.open();
        document.write(html);
        document.close();
        return;
      }
      const samePage = finalUrl.pathname + finalUrl.search === here;
      setUrl(finalUrl, samePage || options.back);
      const nodes = show(doc);
      runScripts(nodes);
      if (options.form) refill(options.form);

      const invalid = options.form && document.querySelector("[aria-invalid=true]");
      const focus = invalid || nodes.map((n) => n.querySelector && n.querySelector("[autofocus]")).find(Boolean);
      const anchor = hashTarget(finalUrl);
      if (options.back) scrollTo(...(scrolls[id] || [0, 0]));
      else if (anchor) anchor.scrollIntoView();
      else if (!((options.form || options.keep) && samePage)) scrollTo(0, 0);
      if (focus) focus.focus();
      status.textContent = document.title;

      startRust(nodes);
      loaded();
    } catch (e) {
      if (e.name === "AbortError" || stale()) return;
      // A GET is safe to repeat as a normal page load; a form is not.
      if (!isPost) return location.assign(url);
      console.error(e);
      tellFailure();
    } finally {
      if (!stale()) root.removeAttribute("data-loading");
    }
  }

  // A form answered with something that is not a page.
  async function showOther(res) {
    if (/^attachment/i.test(res.headers.get("content-disposition") || "")) {
      const name = /filename="?([^";]+)/i.exec(res.headers.get("content-disposition"));
      const a = document.createElement("a");
      a.href = URL.createObjectURL(await res.blob());
      a.download = name ? name[1] : "";
      a.click();
      setTimeout(() => URL.revokeObjectURL(a.href), 60000);
    } else if (res.status !== 204) {
      const pre = document.createElement("pre");
      pre.textContent = await res.text();
      document.body.replaceChildren(pre);
    }
  }

  function tellFailure() {
    status.style.cssText = "position:fixed;inset:auto 1rem 1rem;padding:.75rem 1rem;background:#7f1d1d;color:#fff;border-radius:.5rem;text-align:center;z-index:9999";
    status.textContent = "Could not reach the server. Please try again.";
    document.dispatchEvent(new CustomEvent("chy:error"));
  }

  // ---- forms ----

  // Long values do not fit in the session, so put them back from here.
  function refill({ action, data }) {
    for (const form of document.forms) {
      if (form.getAttribute("action") !== action || !form.querySelector("input[name=_token][data-failed]")) continue;
      for (const [name, value] of data) {
        const field = form.elements.namedItem(name);
        const isText = field instanceof HTMLTextAreaElement || (field instanceof HTMLInputElement && ["text", "search", "url", "tel", "email"].includes(field.type));
        if (isText && !field.value && typeof value === "string") field.value = value;
      }
    }
  }

  const sending = new WeakSet();
  document.addEventListener("submit", async (event) => {
    const form = event.target;
    const button = event.submitter;
    const from = (name) => (button && button.getAttribute("form" + name)) || form.getAttribute(name) || "";
    const method = from("method").toLowerCase() || "get";
    const url = new URL(from("action") || location.href, document.baseURI);
    const target = from("target");
    const enctype = from("enctype").toLowerCase();
    if (event.defaultPrevented || form.closest("[data-reload]") || (target && target !== "_self")) return;
    if (url.origin !== location.origin || !["get", "post"].includes(method) || enctype === "text/plain") return;
    event.preventDefault();
    if (sending.has(form)) return;

    const data = new FormData(form);
    if (button && button.name) data.append(button.name, button.value);
    const fields = [...data].map(([k, v]) => [k, typeof v === "string" ? v : v.name]);
    if (method === "get") {
      url.search = new URLSearchParams(fields);
      return visit(url);
    }
    sending.add(form);
    await visit(url, {
      body: enctype === "multipart/form-data" ? data : new URLSearchParams(fields),
      form: { action: form.getAttribute("action"), data: [...data] },
    });
    sending.delete(form);
  });

  // ---- links ----
  document.addEventListener("click", (event) => {
    if (event.defaultPrevented || event.button || event.metaKey || event.ctrlKey || event.shiftKey || event.altKey) return;
    const a = event.target.closest && event.target.closest("a[href]");
    if (!(a instanceof HTMLAnchorElement) || a.hasAttribute("download") || a.closest("[data-reload]")) return;
    if ((a.target && a.target !== "_self") || a.origin !== location.origin) return;
    const url = new URL(a.href);
    if (url.hash && url.pathname + url.search === here) {
      const anchor = hashTarget(url);
      if (!anchor) return;
      event.preventDefault();
      saveScroll();
      setUrl(url, url.href === location.href);
      anchor.scrollIntoView();
      return;
    }
    event.preventDefault();
    visit(url);
  });

  addEventListener("popstate", (event) => {
    saveScroll();
    id = (event.state && event.state.chy) || newId();
    if (!event.state) history.replaceState({ chy: id }, "");
    if (location.pathname + location.search === here) {
      const anchor = hashTarget(location);
      if (scrolls[id]) scrollTo(...scrolls[id]);
      else if (anchor) anchor.scrollIntoView();
      return;
    }
    here = location.pathname + location.search;
    visit(new URL(location.href), { back: true });
  });

  // For scripts: `go("/posts")` and `refresh()`.
  window.chy = {
    go: (url) => {
      const to = new URL(url, location.href);
      return to.origin === location.origin ? visit(to) : location.assign(to);
    },
    refresh: () => visit(new URL(location.href), { keep: true }),
  };
})();
