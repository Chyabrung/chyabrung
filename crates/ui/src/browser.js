// Served at /_chy/app.js. Starts islands, and moves between pages without a
// full page load: links and forms are fetched, and only the part of the page
// that differs is replaced, so shared layouts keep their state.
(() => {
  const script = document.currentScript;
  const root = document.documentElement;

  // ---- islands ----
  const wasm = script.dataset.islands
    ? import(script.dataset.islands).then(async (mod) => {
        await mod.default();
        if (mod.hydrate) mod.hydrate();
        return mod;
      })
    : null;
  if (wasm) wasm.catch((e) => console.error("Could not start the islands:", e));

  async function startIslands(nodes) {
    if (!wasm) return;
    const mod = await wasm;
    const parents = [];
    window.__hydrateIsland = startIsland;
    async function startIsland(el, name) {
      if (!mod[name]) return console.warn(`Island ${name} is not in the browser build; run \`chy build\`.`);
      const parent = parents[parents.length - 1];
      if (parent) parent();
      await mod[name](el);
    }
    async function walk(node) {
      if (node.nodeType !== Node.ELEMENT_NODE) return;
      const tag = node.localName;
      if (tag === "leptos-island") await startIsland(node, node.dataset.component);
      if (tag === "leptos-children") parents.push(node.$$on_hydrate);
      for (const child of [...node.children]) await walk(child);
      if (tag === "leptos-children") parents.pop();
    }
    for (const node of nodes) if (node.isConnected) await walk(node);
  }

  const loaded = () => document.dispatchEvent(new CustomEvent("chy:load", { detail: { url: location.href } }));

  startIslands([document.body]).catch(() => {});
  loaded();
  if (!("nav" in script.dataset)) return;

  // ---- replacing content ----

  // The nested slots of a page, outermost first. Each layout marks where its
  // children go with comments.
  function slots(doc) {
    const walker = doc.createTreeWalker(doc.body, NodeFilter.SHOW_COMMENT);
    const all = [];
    const open = [];
    while (walker.nextNode()) {
      const text = walker.currentNode.data;
      if (text.startsWith("chy:slot ")) {
        const slot = { key: text.slice(9), start: walker.currentNode };
        all.push(slot);
        open.push(slot);
      } else if (text === "chy:end" && open.length) {
        open.pop().end = walker.currentNode;
      }
    }
    return all.filter((s) => s.end);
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

  function show(doc) {
    const now = slots(document);
    const next = slots(doc);
    let i = 0;
    while (now[i + 1] && next[i + 1] && now[i + 1].key === next[i + 1].key) i++;
    const { start, end } = now[i];
    while (start.nextSibling !== end) start.nextSibling.remove();
    const added = [];
    while (next[i].start.nextSibling !== next[i].end) {
      const node = document.adoptNode(next[i].start.nextSibling);
      end.before(node);
      added.push(node);
    }
    document.title = doc.title;
    const metas = "meta[name]:not([name=viewport])";
    document.head.querySelectorAll(metas).forEach((m) => m.remove());
    document.head.append(...doc.head.querySelectorAll(metas));
    return added;
  }

  // The end of a streamed page: its content takes the loading view's place.
  function reveal(doc) {
    const template = doc.getElementById("chy-resolved");
    const loading = document.getElementById("chy-suspense");
    if (!template || !loading) return [];
    const nodes = [...document.importNode(template.content, true).childNodes];
    loading.replaceWith(...nodes);
    if (template.dataset.title) document.title = template.dataset.title;
    return nodes;
  }

  const parse = (html) => new DOMParser().parseFromString(html, "text/html");
  const isOurs = (doc) => doc.querySelector('script[src^="/_chy/app.js"][data-nav]') && slots(doc).length > 0;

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

  // options: body (a POST), back (from the history), form (that was submitted)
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

    let moved = false;
    function display(doc, finalUrl) {
      const samePage = finalUrl.pathname + finalUrl.search === here;
      if (!moved) setUrl(finalUrl, samePage || options.back);
      moved = true;
      const nodes = show(doc);
      runScripts(nodes);
      return { nodes, samePage };
    }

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

      // Show the layout and loading view of a streamed page as soon as they arrive.
      const reader = res.body.pipeThrough(new TextDecoderStream()).getReader();
      let html = "";
      let first = null;
      for (;;) {
        const { done, value } = await reader.read();
        if (stale()) return;
        if (done) break;
        html += value;
        if (!first && html.includes("<!--chy:more-->")) {
          const partial = parse(html);
          if (slots(partial).length) first = display(partial, finalUrl);
        }
      }
      const doc = parse(html);
      if (!first && !isOurs(doc)) {
        if (!isPost) return location.assign(finalUrl);
        document.open();
        document.write(html);
        document.close();
        return;
      }
      const page = first || display(doc, finalUrl);
      const revealed = first ? reveal(doc) : [];
      runScripts(revealed);
      if (options.form) refill(options.form);

      const invalid = options.form && document.querySelector("[aria-invalid=true]");
      const focus = invalid || page.nodes.concat(revealed).map((n) => n.querySelector && n.querySelector("[autofocus]")).find(Boolean);
      const anchor = hashTarget(finalUrl);
      if (options.back) scrollTo(...(scrolls[id] || [0, 0]));
      else if (anchor) anchor.scrollIntoView();
      else if (!(options.form && page.samePage)) scrollTo(0, 0);
      if (focus) focus.focus();
      status.textContent = document.title;

      const apart = revealed.filter((n) => !page.nodes.some((p) => p.contains(n)));
      startIslands([...page.nodes, ...apart]).catch(() => {});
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
})();
