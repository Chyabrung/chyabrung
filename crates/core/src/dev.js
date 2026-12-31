// Under `chy dev`: after a change to the code, bring the page up to date
// without reloading it. Three versions are compared: the page as the server
// sent it before, as it sends it now, and the page here. Only what changed
// between the first two is changed here, so typed text, open dialogs, scroll
// positions and what scripts did stay. A changed script needs a full reload,
// which keeps typed text and open dialogs.
(() => {
  // The error shown over a page is a page itself.
  if (location.href === "about:srcdoc") return;
  const KEY = "chy:dev";
  const isElement = (n) => n.nodeType === Node.ELEMENT_NODE;

  // ---- what scripts look for ----

  // `dev_start.js` keeps the selectors the scripts of the app have used. A new
  // element they would have found needs a reload: they set up elements when
  // they start.
  const dev = window.__chyDev || { looked: new Set() };
  const quietly = (f) => {
    dev.quiet = true;
    try {
      return f();
    } finally {
      dev.quiet = false;
    }
  };
  const isLookedFor = (node) =>
    isElement(node) &&
    [...dev.looked].some((selector) => {
      try {
        return node.matches(selector) || node.querySelector(selector);
      } catch (_) {
        return false;
      }
    });

  // ---- reloading ----

  const fields = () =>
    [...document.querySelectorAll("input, textarea, select")].filter((f) => !["hidden", "password", "file", "submit", "button"].includes(f.type));
  const nameOf = (f) => `${f.form ? f.form.getAttribute("action") : ""}|${f.id}|${f.name}|${f.type}|${f.type === "radio" ? f.value : ""}`;
  const isSwitch = (f) => f.type === "checkbox" || f.type === "radio";
  // Put back what was typed, the open dialogs and the scroll position.
  let saved = null;
  function restore() {
    if (!saved) return;
    for (const f of fields()) {
      const i = saved.values.findIndex(([name]) => name === nameOf(f));
      if (i < 0) continue;
      const [[, value]] = saved.values.splice(i, 1);
      if (isSwitch(f)) f.checked = value;
      else f.value = value;
    }
    saved.dialogs = saved.dialogs.filter((id) => {
      const dialog = document.getElementById(id);
      if (!dialog || !dialog.showModal) return true;
      if (!dialog.open) dialog.showModal();
      return false;
    });
    scrollTo(...saved.scroll);
  }
  try {
    saved = JSON.parse(sessionStorage.getItem(KEY));
    sessionStorage.removeItem(KEY);
  } catch (_) {}
  if (saved && saved.url !== location.href) saved = null;
  if (saved) {
    quietly(restore);
    // Again when parts arrive that come later, until the user goes on.
    const again = () => quietly(restore);
    const stop = () => (saved = null);
    document.addEventListener("chy:load", again);
    document.addEventListener("chy:update", again);
    for (const type of ["wheel", "touchstart", "pointerdown", "keydown", "chy:show"]) document.addEventListener(type, stop, { once: true, capture: true });
    setTimeout(stop, 5000);
  }

  function reload() {
    const changed = fields().filter((f) =>
      isSwitch(f) ? f.checked !== f.defaultChecked : f.options ? ![...f.options].every((o) => o.selected === o.defaultSelected) : f.value !== f.defaultValue,
    );
    const values = changed.map((f) => [nameOf(f), isSwitch(f) ? f.checked : f.value]);
    const dialogs = [...document.querySelectorAll("dialog[open][id]")].map((d) => d.id);
    try {
      sessionStorage.setItem(KEY, JSON.stringify({ url: location.href, values, dialogs, scroll: [scrollX, scrollY] }));
    } catch (_) {}
    location.reload();
  }

  // ---- what the server sent ----

  // Images and scripts in this document do nothing.
  const inert = document.implementation.createHTMLDocument("");
  const copy = (node) => inert.importNode(node, true);

  // Leave out what differs in every answer.
  function clean(html) {
    html.querySelectorAll("[data-toast], #chy-live").forEach((el) => el.remove());
    html.querySelectorAll("[nonce]").forEach((el) => el.removeAttribute("nonce"));
    html.querySelectorAll("[data-rust]").forEach((el) => el.removeAttribute("data-v"));
    return html;
  }

  let before = quietly(() => clean(copy(document.documentElement)));
  document.addEventListener("chy:show", (e) => {
    before = clean(copy(e.detail.doc.documentElement));
    loaded.clear();
  });

  // The addresses of the `data-load` elements that have loaded.
  const loaded = new Set();
  const twinOf = (html, el) =>
    [...html.querySelectorAll("[data-later]:not(template), [data-load]")].find(
      (e) => e.id === el.id && e.dataset.later === el.dataset.later && e.dataset.load === el.dataset.load,
    );

  // A part has arrived: it belongs to what the server sent.
  document.addEventListener("chy:replace", ({ detail: { old, nodes } }) => {
    if (!old.matches("[data-later], [data-load]")) return;
    if (old.dataset.load) loaded.add(old.dataset.load);
    const twin = twinOf(before, old);
    if (!twin) return;
    const part = inert.createElement("div");
    part.append(...nodes.map(copy));
    twin.replaceWith(...clean(part).childNodes);
  });

  // Put the parts that come later, and those that were loaded, in their place.
  async function complete(now) {
    for (const part of now.querySelectorAll("template[data-later]")) {
      const place = [...now.querySelectorAll("[data-later]:not(template)")].find((el) => el.dataset.later === part.dataset.later);
      if (place && part.content.childNodes.length) place.replaceWith(...part.content.childNodes);
      part.remove();
    }
    for (let i = 0; i < 50; i++) {
      const el = [...now.querySelectorAll("[data-load]:not([data-append])")].find((e) => loaded.has(e.dataset.load) && !e.dataset.tried);
      if (!el) break;
      const { res, html } = await fetchPage(el.dataset.load);
      const part = inert.createElement("template");
      part.innerHTML = html;
      const fresh = el.id && part.content.querySelector(`#${CSS.escape(el.id)}`);
      if (fresh) fresh.removeAttribute("data-load");
      if (res.ok) el.replaceWith(...(fresh ? [fresh] : part.content.childNodes));
      else el.dataset.tried = "1";
    }
    now.querySelectorAll("[data-tried]").forEach((el) => el.removeAttribute("data-tried"));
    return clean(now);
  }

  // Parts that were updated after the page was shown, as they were then.
  const parts = new WeakMap();
  let working = false;
  document.addEventListener("chy:update", (e) => working || parts.set(e.target, copy(e.target)));

  // The content of the body, without our own scripts.
  function contentOf(body) {
    const nodes = [...body.childNodes];
    const at = (data) => nodes.findIndex((n) => n.nodeType === Node.COMMENT_NODE && n.data === data);
    const [start, end] = [at("chy:body"), at("chy:end")];
    return start >= 0 && end >= 0 ? nodes.slice(start + 1, end) : null;
  }

  const layoutOf = (html) => {
    const walker = document.createTreeWalker(html, NodeFilter.SHOW_COMMENT);
    while (walker.nextNode()) if (walker.currentNode.data.startsWith("chy:content ")) return walker.currentNode.data;
    return "";
  };

  const SCRIPT = /^(|module|importmap|(text|application)\/(java|ecma)script)$/i;
  const scriptsOf = (html) =>
    [...html.querySelectorAll("script")]
      .filter((s) => s.dataset.rust || (SCRIPT.test(s.type) && !(s.getAttribute("src") || "").startsWith("/_chy/") && !s.textContent.includes("__chyDev")))
      .map((s) => s.dataset.rust || `${s.type} ${s.getAttribute("src")} ${s.textContent}`)
      .sort()
      .join("\n");

  function needsReload(now) {
    return (
      !window.chy ||
      !contentOf(now.querySelector("body")) ||
      !contentOf(before.querySelector("body")) ||
      layoutOf(before) !== layoutOf(now) ||
      scriptsOf(before) !== scriptsOf(now) ||
      // The rows that were added would be lost.
      Boolean(now.querySelector("[data-load][data-append]"))
    );
  }

  // ---- comparing ----

  const keyOf = (n) => (isElement(n) ? n.outerHTML : `${n.nodeType}${n.data}`);
  function likeness(a, b, keyA, keyB) {
    if (a.nodeName !== b.nodeName) return 0;
    if (!isElement(a)) return keyA === keyB ? 0.5 : a.nodeType === Node.TEXT_NODE ? 0.4 : 0;
    // `form.id` is the field with that name, if the form has one.
    const [idA, idB] = [a, b].map((el) => el.getAttribute("id") || "");
    if (idA !== idB) return 0;
    if (idA) return 4;
    if (keyA === keyB) return 3;
    return a.className === b.className ? 1.2 : 1;
  }

  // Which nodes of `a` and `b` belong together, in order: b's index -> a's.
  function pair(a, b) {
    const [keysA, keysB] = [a.map(keyOf), b.map(keyOf)];
    const found = new Map();
    let start = 0;
    let [endA, endB] = [a.length, b.length];
    while (start < endA && start < endB && keysA[start] === keysB[start]) found.set(start, start++);
    while (endA > start && endB > start && keysA[endA - 1] === keysB[endB - 1]) found.set(--endB, --endA);
    const [rows, columns] = [endA - start, endB - start];
    const best = Array.from({ length: rows + 1 }, () => new Float32Array(columns + 1));
    const like = (i, j) => likeness(a[start + i], b[start + j], keysA[start + i], keysB[start + j]);
    for (let i = rows - 1; i >= 0; i--) {
      for (let j = columns - 1; j >= 0; j--) {
        const both = like(i, j);
        best[i][j] = Math.max(best[i + 1][j], best[i][j + 1], both && both + best[i + 1][j + 1]);
      }
    }
    for (let i = 0, j = 0; i < rows && j < columns; ) {
      if (best[i][j] === best[i + 1][j]) i++;
      else if (best[i][j] === best[i][j + 1]) j++;
      else found.set(start + j++, start + i++);
    }
    return found;
  }

  function updateAttributes(live, old, now) {
    for (const name of new Set([...old.getAttributeNames(), ...now.getAttributeNames()])) {
      const [was, is] = [old.getAttribute(name), now.getAttribute(name)];
      if (was === is) continue;
      if (name === "class") {
        // Scripts add classes too.
        live.classList.remove(...old.classList);
        live.classList.add(...now.classList);
      } else if (is === null) live.removeAttribute(name);
      else live.setAttribute(name, is);
    }
  }

  function updateNode(live, old, now, added) {
    if (old.isEqualNode(now)) return live;
    if (!isElement(live)) {
      live.data = now.data;
      return live;
    }
    if (live.matches("[data-keep][id]")) return live;
    if (parts.has(live)) {
      old = parts.get(live);
      parts.delete(live);
      if (old.isEqualNode(now)) return live;
    }
    if (now.matches("[data-load], template")) {
      const fresh = document.importNode(now, true);
      live.replaceWith(fresh);
      added.push(fresh);
      return fresh;
    }
    updateAttributes(live, old, now);
    // What is in it belongs to React.
    if (live.hasAttribute("data-react")) return live;
    updateNodes([...live.childNodes], [...old.childNodes], [...now.childNodes], live, live.firstChild, added);
    return live;
  }

  // `first` is where the first node goes.
  function updateNodes(live, old, now, parent, first, added) {
    const here = pair(live, old);
    const back = pair(old, now);
    const stays = new Set(back.values());
    let last = null;
    now.forEach((fresh, i) => {
      const was = back.get(i);
      const mine = was === undefined ? undefined : live[here.get(was)];
      if (mine) last = updateNode(mine, old[was], fresh, added);
      // A script took it away.
      else if (was !== undefined && old[was].isEqualNode(fresh)) return;
      else {
        const node = document.importNode(fresh, true);
        parent.insertBefore(node, last ? last.nextSibling : first);
        added.push(node);
        last = node;
      }
    });
    here.forEach((mine, was) => stays.has(was) || live[mine].remove());
  }

  // ---- the head ----

  const pathOf = (link) => new URL(link.getAttribute("href"), location.href).pathname;

  // The old stylesheet stays until the new one is there.
  function updateStyles(now) {
    const sheets = (html) => [...html.querySelectorAll("head link[rel=stylesheet]")];
    const mine = sheets(document);
    const next = sheets(now);
    for (const link of next) {
      if (mine.some((l) => l.getAttribute("href") === link.getAttribute("href"))) continue;
      const fresh = document.importNode(link, true);
      const old = mine.find((l) => pathOf(l) === pathOf(link));
      if (old) {
        fresh.onload = fresh.onerror = () => old.remove();
        old.after(fresh);
      } else document.head.append(fresh);
    }
    for (const link of sheets(before)) {
      if (next.some((l) => pathOf(l) === pathOf(link))) continue;
      mine.filter((l) => pathOf(l) === pathOf(link)).forEach((l) => l.remove());
    }
    const styles = (html) => [...html.querySelectorAll("head style")];
    const [was, is] = [styles(before), styles(now)];
    const has = (list, style) => list.some((s) => s.textContent === style.textContent);
    for (const style of is) if (!has(was, style)) document.head.append(document.importNode(style, true));
    for (const style of styles(document)) if (has(was, style) && !has(is, style)) style.remove();
  }

  function apply(now, doc) {
    const added = [];
    const [old, next] = [before.querySelector("body"), now.querySelector("body")];
    const title = (html) => html.querySelector("title")?.textContent;
    if (title(before) !== title(now)) document.title = doc.title;
    updateStyles(now);
    updateAttributes(document.documentElement, before, now);
    updateAttributes(document.body, old, next);
    const live = contentOf(document.body);
    const start = [...document.body.childNodes].find((n) => n.nodeType === Node.COMMENT_NODE && n.data === "chy:body");
    updateNodes(live, contentOf(old), contentOf(next), document.body, start.nextSibling, added);
    before = now;
    working = true;
    window.chy.updated(doc, added);
    working = false;
    return added;
  }

  // ---- errors ----

  // A page that fails now is shown over the one that worked.
  let failure = null;
  function showError(html) {
    hideError();
    failure = document.createElement("div");
    failure.style.cssText = "position:fixed;inset:0;z-index:2147483647;background:#fff";
    const frame = document.createElement("iframe");
    frame.setAttribute("sandbox", "allow-scripts");
    frame.srcdoc = html;
    frame.style.cssText = "width:100%;height:100%;border:0";
    const close = document.createElement("button");
    close.textContent = "Close";
    close.style.cssText = "position:absolute;top:12px;right:24px;padding:6px 14px;border:0;border-radius:6px;background:#111;color:#fff;font:14px system-ui;cursor:pointer";
    close.onclick = hideError;
    failure.append(frame, close);
    // In an open dialog, so that it is not below it.
    ([...document.querySelectorAll("dialog:modal")].pop() || document.documentElement).append(failure);
  }
  function hideError() {
    if (failure) failure.remove();
    failure = null;
  }

  // ---- updating ----

  // The app may still be starting.
  async function fetchPage(url) {
    for (let tries = 0; ; tries++) {
      try {
        const res = await fetch(url, { headers: { accept: "text/html" }, cache: "no-store" });
        return { res, html: await res.text() };
      } catch (e) {
        if (tries === 300) throw e;
        await new Promise((done) => setTimeout(done, 100));
      }
    }
  }

  async function update() {
    const url = location.pathname + location.search;
    const page = window.__chyPage;
    const { res, html } = await fetchPage(url);
    // The user went on to another page meanwhile.
    if (page !== window.__chyPage || url !== location.pathname + location.search) return update();
    if (!window.chy) return reload();
    if (res.status >= 500) return showError(html);
    hideError();
    const to = new URL(res.url);
    if (to.pathname + to.search !== url) return location.assign(to);
    const doc = new DOMParser().parseFromString(html, "text/html");
    const now = await complete(copy(doc.documentElement));
    if (page !== window.__chyPage || url !== location.pathname + location.search) return update();
    quietly(() => {
      if (needsReload(now)) return reload();
      try {
        if (apply(now, doc).some(isLookedFor)) reload();
      } catch (e) {
        console.error(e);
        reload();
      }
    });
  }

  let running = false;
  let again = false;
  new EventSource("RELOAD_URL").onmessage = async () => {
    again = true;
    if (running) return;
    running = true;
    while (again) {
      again = false;
      await update().catch((e) => console.error(e));
    }
    running = false;
  };
})();
