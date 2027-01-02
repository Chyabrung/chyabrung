// Served at /_chy/app.js. Starts the Rust scripts and React components of views, moves between pages
// without a full page load, updates parts of a page (`data-update`,
// `data-append`, `data-search`, `data-load`, `data-live`), runs the calls of
// live pages (`chy:click`), and the small widgets: toasts, dialogs, menus, tabs
// and the dark mode switch.
(() => {
  const root = document.documentElement;

  // The live page shown now, if it is one.
  let livePage = null;

  // The elements among `nodes` and inside them that match.
  const all = (nodes, selector) =>
    [...nodes].flatMap((n) => (n.nodeType === Node.ELEMENT_NODE ? [...(n.matches(selector) ? [n] : []), ...n.querySelectorAll(selector)] : []));
  // `form.id` and `form.type` are the fields with those names, if the form has them.
  const idOf = (el) => el.getAttribute("id");
  const isOurSite = (url) => url.origin === location.origin;
  const resetForm = (form) => HTMLFormElement.prototype.reset.call(form);
  const find = (selector, doc = document) => {
    try {
      return doc.querySelector(selector);
    } catch (_) {
      console.error(`"${selector}" is not a CSS selector, e.g. #comments`);
      return null;
    }
  };

  // ---- default looks ----

  // `:where` has no weight, so any rule of the app wins.
  try {
    const sheet = new CSSStyleSheet();
    sheet.replaceSync(`
      [chy\\:loading]:not([data-loading]) { display: none !important }
      :where(html[data-loading]:not([data-no-progress]))::before {
        content: ""; position: fixed; inset: 0 auto auto 0; height: 3px; width: 100%; z-index: 2147483647;
        background: var(--chy-progress, #2563eb); transform-origin: left; pointer-events: none;
        animation: chy-progress 8s cubic-bezier(.1,.7,.1,1) .15s both;
      }
      @keyframes chy-progress { from { transform: scaleX(0) } to { transform: scaleX(.95) } }
      :where(button[aria-busy=true]) { cursor: progress; opacity: .75 }
      :where(button[aria-busy=true])::after {
        content: ""; display: inline-block; width: .8em; height: .8em; margin-inline-start: .5em; vertical-align: -.1em;
        border: 2px solid currentColor; border-inline-end-color: transparent; border-radius: 50%;
        animation: chy-spin .7s linear infinite;
      }
      @keyframes chy-spin { to { transform: rotate(1turn) } }
      :where(#chy-toasts) {
        position: fixed; inset: auto 1rem 1rem auto; z-index: 2147483646; display: grid; gap: .5rem;
        width: min(22rem, calc(100vw - 2rem)); margin: 0; padding: 0; border: 0; background: none; overflow: visible;
      }
      :where(#chy-toasts > *) {
        padding: .75rem 1rem; border-radius: .5rem; background: #1c1917; color: #fff; cursor: pointer;
        box-shadow: 0 8px 24px rgb(0 0 0 / .2); font: 500 .9rem/1.4 system-ui, sans-serif; animation: chy-toast .2s ease-out;
      }
      :where(#chy-toasts > [data-toast=success]) { background: #166534 }
      :where(#chy-toasts > [data-toast=error]) { background: #991b1b }
      @keyframes chy-toast { from { opacity: 0; transform: translateY(.5rem) } }
      @media (prefers-reduced-motion: reduce) {
        :where(#chy-toasts > *) { animation: none }
        ::view-transition-group(*), ::view-transition-old(*), ::view-transition-new(*) { animation: none !important }
      }
    `);
    document.adoptedStyleSheets = [...document.adoptedStyleSheets, sheet];
  } catch (_) {}

  // ---- Rust scripts ----
  let rust = null;
  async function startRust(nodes, skip = () => false) {
    // Whether each script belongs to the page or to its layout, which stays.
    const names = new Map();
    let version = "0";
    for (const tag of all(nodes, "[data-rust]")) {
      if (skip(tag)) continue;
      names.set(tag.dataset.rust, inContent(tag) ? "__chyPage" : "__chyFrame");
      version = tag.dataset.v;
    }
    if (!names.size) return;
    const at = { __chyPage: window.__chyPage, __chyFrame: window.__chyFrame };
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
    for (const [name, scope] of names) {
      if (at[scope] !== window[scope]) continue;
      window.__chyScope = scope;
      if (mod[name]) mod[name]();
      else console.error("A Rust script of this page is not in the build. Fix the errors `chy dev` shows, or run `chy build`.");
    }
  }

  // ---- React components ----

  // `{{ react("Chart", sales=sales) }}` in a view. The component is started
  // once, and gets new props when the server sends other ones.
  const components = new Map();
  function startReact(nodes, skip = () => false) {
    // The components of parts that are gone. Moved ones are in the page again.
    for (const [el, component] of components) {
      if (el.isConnected) continue;
      components.delete(el);
      component.stop();
    }
    for (const el of all(nodes, "[data-react]")) if (!skip(el) && !components.has(el)) components.set(el, startComponent(el));
  }

  function startComponent(el) {
    let shown = null;
    let src = null;
    let turn = 0;
    async function show() {
      const mine = ++turn;
      const name = el.dataset.react;
      if (!el.dataset.src) return console.error(`The React component ${name} is not built. Run \`chy dev\` or \`chy build\`, and fix the errors it shows.`);
      try {
        if (src !== el.dataset.src) {
          const wanted = el.dataset.src;
          // Only what `chy` built: HTML of a user must not start other scripts.
          const [js, css] = [wanted, el.dataset.css].map((file) => file && new URL(file, location.href));
          for (const url of [js, css]) if (url && !(isOurSite(url) && url.pathname.startsWith("/_chy/react/"))) throw new Error(`${url} is not a built component`);
          const [module] = await Promise.all([import(js.href), addStyles(el.dataset.css)]);
          // Changed again, or gone, while it was loading.
          if (mine !== turn) return;
          if (shown) shown.unmount();
          el.replaceChildren();
          shown = module.default(el);
          src = wanted;
        }
        shown.render(JSON.parse(el.dataset.props));
      } catch (e) {
        console.error(`The React component ${name} could not start.`, e);
      }
    }
    const watch = new MutationObserver(show);
    watch.observe(el, { attributes: true, attributeFilter: ["data-src", "data-props"] });
    show();
    return {
      stop() {
        turn++;
        watch.disconnect();
        if (shown) shown.unmount();
      },
    };
  }

  // The styles a component imports. It waits for them, so that it never shows without.
  function addStyles(href) {
    if (!href || document.querySelector(`link[data-react-css="${CSS.escape(href)}"]`)) return null;
    const link = document.createElement("link");
    link.rel = "stylesheet";
    link.href = href;
    link.dataset.reactCss = href;
    return new Promise((done) => {
      link.onload = link.onerror = done;
      document.head.append(link);
    });
  }

  const loaded = () => document.dispatchEvent(new CustomEvent("chy:load", { detail: { url: location.href } }));

  // They change when the content, or the whole layout, is replaced.
  window.__chyPage = 1;
  window.__chyFrame = 1;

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
  function runScripts(nodes, skip) {
    for (const old of all(nodes, "script")) {
      if (skip(old)) continue;
      const copy = document.createElement("script");
      for (const a of old.attributes) copy.setAttribute(a.name, a.value);
      copy.textContent = old.textContent;
      old.replaceWith(copy);
      const i = nodes.indexOf(old);
      if (i >= 0) nodes[i] = copy;
    }
  }

  // Put `mine` where `fresh` is. `moveBefore` keeps videos playing and iframes
  // loaded, in browsers that have it.
  function takePlace(mine, fresh) {
    try {
      fresh.parentNode.moveBefore(mine, fresh);
    } catch (_) {
      fresh.before(mine);
    }
    fresh.remove();
  }

  const twinOf = (field, nodes) =>
    all(nodes, field.localName).find((el) => (field.id ? el.id === field.id : field.name && el.name === field.name && el.type === field.type));

  // Put the nodes `next` before `end` and remove the nodes `old`. Elements with
  // `data-keep` stay as they are, and with `typing` so does the field in use.
  function exchange(old, next, end, parent, typing) {
    const nodes = [...next].map((n) => document.adoptNode(n));
    for (const node of nodes) parent.insertBefore(node, end);
    const kept = [];
    const keep = (mine, fresh) => {
      if (!mine || !fresh || !fresh.isConnected || kept.some((k) => k.contains(mine))) return;
      const i = nodes.indexOf(fresh);
      if (i >= 0) nodes[i] = mine;
      takePlace(mine, fresh);
      kept.push(mine);
    };
    const mine = all(old, "[data-keep][id]");
    for (const fresh of all(nodes, "[data-keep][id]")) keep(mine.find((el) => idOf(el) === idOf(fresh)), fresh);
    const active = document.activeElement;
    if (typing && active && active.matches("input, textarea, select") && old.some((n) => n.contains(active))) {
      keep(active, twinOf(active, nodes));
      if (document.activeElement !== active) active.focus({ preventScroll: true });
    }
    for (const node of old) if (!kept.includes(node)) node.remove();
    if (mark && !mark.start.isConnected) mark = marks(document.body);
    return { nodes, skip: (el) => kept.some((k) => k.contains(el)) };
  }

  // Start what is inside new content.
  function begin({ nodes, skip }) {
    runScripts(nodes, skip);
    startRust(nodes, skip);
    startReact(nodes, skip);
    scan(nodes, skip);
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

  // After a deploy a stylesheet has another `?v=`. The new one takes the place
  // of the old one, which stays until the new one is there.
  async function renewStyles(doc) {
    const sheets = (html) => [...html.head.querySelectorAll("link[rel=stylesheet][href]")];
    const pathOf = (link) => new URL(link.getAttribute("href"), location.href).pathname;
    const mine = sheets(document);
    const next = sheets(doc);
    const has = (list, link) => list.some((l) => l.getAttribute("href") === link.getAttribute("href"));
    await Promise.all(
      next.map((link) => {
        const old = !has(mine, link) && mine.find((l) => pathOf(l) === pathOf(link) && !has(next, l));
        if (!old) return null;
        const fresh = document.importNode(link, true);
        return new Promise((done) => {
          fresh.onload = fresh.onerror = () => done(old.remove());
          old.after(fresh);
        });
      }),
    );
  }

  // ---- layouts that stay ----

  // The server marks the content of a layout. Between two pages with the same
  // layout only the content is replaced, and around it only what the server
  // changed, so menus, fields and players there go on.
  function marks(tree) {
    const walker = document.createTreeWalker(tree, NodeFilter.SHOW_COMMENT);
    let start = null;
    while (walker.nextNode()) {
      const comment = walker.currentNode;
      if (!start && comment.data.startsWith("chy:content ")) start = comment;
      else if (start && comment.data === "/chy:content") return { start, end: comment, name: start.data };
    }
    return null;
  }

  function between(from, to) {
    const nodes = [];
    for (let n = from.nextSibling; n && n !== to; n = n.nextSibling) nodes.push(n);
    return nodes;
  }

  let mark = marks(document.body);
  function inContent(node) {
    if (!mark) return true;
    const after = mark.start.compareDocumentPosition(node) & Node.DOCUMENT_POSITION_FOLLOWING;
    return Boolean(after && mark.end.compareDocumentPosition(node) & Node.DOCUMENT_POSITION_PRECEDING);
  }

  // Images and scripts in this document do nothing.
  const inert = document.implementation.createHTMLDocument("");

  // Split a page as the server sent it into its layout and its content.
  function split(nodes) {
    const box = inert.createElement("div");
    box.append(...nodes);
    box.querySelectorAll("[data-toast]").forEach((el) => el.remove());
    const place = marks(box);
    const inside = place ? between(place.start, place.end) : [];
    inside.forEach((n) => n.remove());
    // The state of a live page comes after the page.
    const state = box.querySelector("#chy-live");
    if (state) state.remove();
    return { box, name: place && place.name, inside, live: state && { ...state.dataset } };
  }

  const first = content(document);
  let shown = first && split(between(first.start, first.end).map((n) => inert.importNode(n, true)));

  // Parts of the layout that were updated since the page was shown.
  const touched = new Set();
  const isTouched = (node) => [...touched].some((el) => node.contains(el));
  const touch = (el) => inContent(el) || touched.add(el);

  // The nodes of a layout, without those of the content.
  function layoutNodes(nodes) {
    const out = [];
    let inside = false;
    for (const n of nodes) {
      if (n.nodeType === Node.COMMENT_NODE && n.data === "/chy:content") inside = false;
      if (!inside) out.push(n);
      if (n.nodeType === Node.COMMENT_NODE && n.data.startsWith("chy:content ")) inside = true;
    }
    return out;
  }

  // These start something or hold what was typed: new ones are needed.
  const WHOLE = "input, textarea, select, option, script, [data-load], [data-live], [data-tabs]";

  // Bring `live` from what the server sent before to what it sent now.
  // False when that is not possible without replacing `parent`.
  function tend(live, before, now, parent, added) {
    const [a, b, c] = [live, before, now].map(layoutNodes);
    const equal = b.length === c.length && b.every((n, i) => n.isEqualNode(c[i]));
    if (equal && !a.some(isTouched)) return true;
    if (a.length !== b.length || b.length !== c.length) return false;
    return a.every((node, i) => {
      const [old, fresh] = [b[i], c[i]];
      if (old.isEqualNode(fresh) && !isTouched(node)) return true;
      const isElement = node.nodeType === Node.ELEMENT_NODE;
      if (isElement && node.matches("[data-keep][id]") && idOf(node) === idOf(fresh)) return true;
      if (node.nodeName === old.nodeName && old.nodeName === fresh.nodeName) {
        if (!isElement) {
          node.data = fresh.data;
          return true;
        }
        if (!touched.has(node) && !fresh.matches(WHOLE) && !node.matches(WHOLE)) {
          for (const name of new Set([...old.getAttributeNames(), ...fresh.getAttributeNames()])) {
            if (old.getAttribute(name) === fresh.getAttribute(name)) continue;
            if (fresh.hasAttribute(name)) node.setAttribute(name, fresh.getAttribute(name));
            else node.removeAttribute(name);
          }
          if (tend([...node.childNodes], [...old.childNodes], [...fresh.childNodes], node, added)) return true;
        }
      }
      if (node.contains(mark.start)) return false;
      added.push(exchange([node], [document.importNode(fresh, true)], node.nextSibling, parent));
      return true;
    });
  }

  // Show another page. Gives the new parts, to be started with `begin`.
  function show(doc) {
    document.dispatchEvent(new CustomEvent("chy:show", { detail: { doc } }));
    window.__chyPage++;
    const { start, end } = content(document);
    const inBody = content(doc);
    const next = split(between(inBody.start, inBody.end));
    let added = [];
    const live = between(start, end);
    const stays = mark && shown && shown.name === next.name && tend(live, [...shown.box.childNodes], [...next.box.childNodes], end.parentNode, added);
    if (stays) {
      added.push(exchange(between(mark.start, mark.end), next.inside, mark.end, mark.end.parentNode));
    } else {
      window.__chyFrame++;
      const whole = document.importNode(next.box, true);
      const place = marks(whole);
      if (place) place.end.before(...next.inside);
      added = [exchange(between(start, end), whole.childNodes, end, end.parentNode)];
      mark = marks(document.body);
    }
    shown = next;
    touched.clear();
    showHead(doc);
    openLive(next.live);
    return added;
  }

  function showHead(doc) {
    document.title = doc.title;
    if (doc.body.className !== bodyClass) document.body.className = bodyClass = doc.body.className;
    const metas = 'meta[name]:not([name=viewport]), meta[property], link[rel=canonical], script[type="application/ld+json"]';
    document.head.querySelectorAll(metas).forEach((m) => m.remove());
    document.head.append(...doc.head.querySelectorAll(metas));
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
    let name = url.hash.slice(1);
    try {
      name = decodeURIComponent(name);
    } catch (_) {
      // `#100%` is a name as it is.
    }
    return name ? document.getElementById(name) || document.getElementsByName(name)[0] : null;
  }

  // Screen readers do not notice replaced content, so say the new title.
  const status = document.createElement("div");
  status.setAttribute("role", "status");
  status.style.cssText = "position:absolute;width:1px;height:1px;overflow:hidden;clip-path:inset(50%)";
  document.body.append(status);

  // ---- requests ----

  // Forms being sent. Live updates wait for them, so that they do not use up
  // the messages meant for the page after the form.
  let sendingForms = 0;

  const prefetched = new Map();
  const FRESH = 10000;

  function forgetPrefetched() {
    prefetched.forEach((p) => p.abort.abort());
    prefetched.clear();
  }

  function send(url, options = {}) {
    return fetch(url, { headers: { accept: "text/html", "x-chy-nav": "1" }, ...options });
  }

  // Open another site. A browser never runs a `javascript:` address it is
  // redirected to, but `location.assign` does.
  function leave(url) {
    if (url.protocol === "javascript:") throw new Error("A redirect to a javascript: address was stopped");
    location.assign(url);
  }

  const MAX_REDIRECTS = 20;

  // Fetch, and follow redirects. `null` when the browser left for another site.
  async function request(url, { body, signal, background, redirects = 0 } = {}) {
    url = new URL(url, location.href);
    if (!isOurSite(url)) throw new Error(`${url} is on another site`);
    const isPost = body !== undefined;
    const key = url.pathname + url.search;
    const ready = prefetched.get(key);
    let res = null;
    if (isPost) {
      forgetPrefetched();
    } else if (ready && !background) {
      prefetched.delete(key);
      if (Date.now() - ready.at < FRESH) res = await ready.response;
    }
    res ||= await send(url, { method: isPost ? "POST" : "GET", body, signal });
    const target = res.headers.get("x-chy-location");
    if (!target) return { res, url, isPost, redirected: redirects > 0 };
    const next = new URL(target, res.url);
    if (next.origin !== location.origin) {
      if (!background) leave(next);
      return null;
    }
    if (redirects === MAX_REDIRECTS) throw new Error(`${key} redirects without end`);
    return request(next, { signal, background, redirects: redirects + 1 });
  }

  const isHtml = (res) => (res.headers.get("content-type") || "").startsWith("text/html");

  // Parts that take longer come after the page, in the same answer.
  const LATER = "<!--chy:later-->";
  const NEXT = "<!--chy:next-->";

  // Read an answer up to its later parts. `follow` shows those as they come,
  // and `whole` gives all of the HTML.
  async function open(res) {
    const nothing = { follow: () => {}, stop: () => {} };
    if (!res.headers.has("x-chy-later")) {
      const html = await res.text();
      return { ...nothing, html, whole: async () => html };
    }
    const reader = res.body.pipeThrough(new TextDecoderStream()).getReader();
    let text = "";
    const more = async () => {
      const { done, value } = await reader.read();
      if (!done) text += value;
      return !done;
    };
    while (!text.includes(LATER)) if (!(await more())) return { ...nothing, html: text, whole: async () => text };
    const at = text.indexOf(LATER);
    const html = text.slice(0, at);
    const stop = () => reader.cancel().catch(() => {});
    const whole = async () => {
      while (await more());
      return text;
    };
    const follow = async () => {
      const page = window.__chyPage;
      text = text.slice(at + LATER.length);
      try {
        for (;;) {
          const end = text.indexOf(NEXT);
          if (page !== window.__chyPage) return stop();
          if (end >= 0) {
            const part = document.createElement("template");
            part.innerHTML = text.slice(0, end);
            text = text.slice(end + NEXT.length);
            settle(part.content.querySelector("template[data-later]"));
          } else if (!(await more())) return;
        }
      } catch (e) {
        if (page !== window.__chyPage || e.name === "AbortError") return;
        console.error(e);
        document.querySelectorAll("[data-later]:not(template)").forEach((el) => el.setAttribute("data-failed-load", ""));
      }
    };
    return { html, follow, stop, whole };
  }

  // Put a later part in its place.
  function settle(part) {
    if (!part) return;
    const place = [...document.querySelectorAll("[data-later]:not(template)")].find((el) => el.dataset.later === part.dataset.later);
    if (!place) return;
    if (part.hasAttribute("data-error") && !part.content.childNodes.length) place.setAttribute("data-failed-load", "");
    else replaceWith(place, part.content.childNodes);
  }

  // The later parts of the first page arrive while the browser reads it.
  function settleFirst() {
    const arrived = () => {
      for (const part of document.querySelectorAll("body > template[data-later]")) {
        // What follows a part says that it is complete.
        if (!part.nextSibling) continue;
        part.remove();
        if (window.__chyPage === 1) settle(part);
      }
    };
    if (document.readyState === "loading") {
      const observer = new MutationObserver(arrived);
      observer.observe(document.body, { childList: true });
      document.addEventListener("DOMContentLoaded", () => {
        observer.disconnect();
        arrived();
      });
    }
    arrived();
  }

  // Where the browser is after this response.
  function addressOf({ res, url, isPost }) {
    const to = new URL(isPost && !res.redirected ? location.href : res.url);
    if (!isPost || res.redirected) to.hash = to.hash || url.hash;
    return to;
  }

  // ---- visiting ----
  let visits = 0;
  let visiting = false;
  let abort = null;

  // Show a whole page. options: back (from the history), form (that was
  // submitted), element (that form itself), keep (the scroll position)
  async function display(doc, url, options) {
    const paint = () => {
      const samePage = url.pathname + url.search === here;
      setUrl(url, samePage || options.back);
      showToasts(doc);
      const added = show(doc);
      if (options.form) refill(options.form);
      if (!options.keep) document.querySelectorAll("dialog[open]").forEach((d) => d.closest("[data-keep]") || d.close());
      added.forEach(begin);

      const invalid = options.form && document.querySelector("[aria-invalid=true]");
      const dialog = invalid && invalid.closest("dialog:not([open])");
      if (dialog) dialog.showModal();
      // A form in the layout is still there, with what was typed.
      if (options.element && options.element.isConnected && !document.querySelector("[data-failed]")) resetForm(options.element);
      const focus = invalid || all(added.flatMap((part) => part.nodes), "[autofocus]").find((el) => !el.closest("dialog:not([open])"));
      const anchor = hashTarget(url);
      if (options.back) scrollTo(...(scrolls[id] || [0, 0]));
      else if (anchor) anchor.scrollIntoView();
      else if (!((options.form || options.keep) && samePage)) scrollTo(0, 0);
      if (focus) focus.focus();
      status.textContent = document.title;
      loaded();
    };
    if (!document.startViewTransition || !root.hasAttribute("data-transition") || options.keep) return paint();
    const transition = (moving = document.startViewTransition(paint));
    transition.ready.catch(() => {});
    transition.finished.catch(() => {}).finally(() => moving === transition && (moving = null));
    await transition.updateCallbackDone;
  }

  // While a transition runs, the browser gives clicks to nothing. A press ends
  // it, and the click goes to what is there.
  let moving = null;
  let missed = false;
  addEventListener("pointerdown", () => {
    missed = Boolean(moving);
    if (moving) moving.skipTransition();
  });
  addEventListener("click", (event) => {
    if (!missed || event.target !== root) return;
    missed = false;
    const el = document.elementFromPoint(event.clientX, event.clientY);
    if (!el || el === root) return;
    const field = el.closest("a, button, input, textarea, select");
    if (field) field.focus();
    el.dispatchEvent(new MouseEvent("click", { bubbles: true, cancelable: true, clientX: event.clientX, clientY: event.clientY }));
  });

  // Show an answer as a page, however it was made.
  async function showAnswer(answer, got, options) {
    const doc = parse(got.html);
    const url = addressOf(answer);
    const turn = visits;
    if (content(doc)) await renewStyles(doc);
    // The user went on to another page meanwhile.
    if (turn !== visits) return got.stop();
    if (isOurs(doc)) {
      await display(doc, url, options);
      got.follow();
      return;
    }
    // The messages for the page after a form are in this answer only, so it
    // cannot be fetched again.
    const once = answer.isPost || answer.redirected || options.redirected;
    if (!once) {
      got.stop();
      return location.assign(url);
    }
    const html = await got.whole();
    if (turn !== visits) return;
    if (!answer.isPost) setUrl(url, options.back || url.pathname + url.search === here);
    streams.forEach((source) => source.close());
    clearInterval(polling);
    document.open();
    document.write(html);
    document.close();
  }

  // options: body (a POST), redirected (by a live page), and those of `display`
  async function visit(url, options = {}) {
    const visitId = ++visits;
    const stale = () => visitId !== visits;
    const isPost = options.body !== undefined;
    if (abort) abort.abort();
    const controller = new AbortController();
    // A submitted form is never cancelled half-way.
    abort = isPost ? null : controller;
    if (!options.back) saveScroll();
    visiting = true;
    root.toggleAttribute("data-loading", true);
    status.textContent = "";
    if (isPost) sendingForms++;

    try {
      const answer = await request(url, { body: options.body, signal: controller.signal });
      if (!answer || stale()) return;
      if (!isHtml(answer.res)) {
        if (answer.isPost) return await showOther(answer.res);
        controller.abort();
        return location.assign(answer.url);
      }
      const got = await open(answer.res);
      if (stale()) return got.stop();
      await showAnswer(answer, got, options);
    } catch (e) {
      if (e.name === "AbortError" || stale()) return;
      // A GET is safe to repeat as a normal page load; a form is not.
      if (!isPost) return location.assign(url);
      console.error(e);
      tellFailure();
    } finally {
      if (isPost) sendingForms--;
      if (!stale()) {
        visiting = false;
        root.removeAttribute("data-loading");
      }
    }
  }

  // ---- updating a part of the page ----

  // A whole page, or a part of one. `<template>` keeps rows without a table.
  function read(html) {
    const doc = parse(html);
    if (content(doc)) return { doc, isPage: true };
    const part = document.createElement("template");
    part.innerHTML = html;
    return { doc: part.content, isPage: false };
  }

  const updated = (el) => el.dispatchEvent(new CustomEvent("chy:update", { bubbles: true }));

  function replaceWith(mine, next, typing) {
    const parent = mine.parentNode;
    next = [...next];
    document.dispatchEvent(new CustomEvent("chy:replace", { detail: { old: mine, nodes: next } }));
    const added = exchange([mine], next, mine.nextSibling, parent, typing);
    begin(added);
    const el = added.nodes.find((n) => n.nodeType === Node.ELEMENT_NODE);
    if (el) {
      touch(el);
      updated(el);
    } else if (parent.nodeType === Node.ELEMENT_NODE) touch(parent);
    return added;
  }

  function fill(mine, next, typing) {
    begin(exchange([...mine.childNodes], next, null, mine, typing));
    touch(mine);
    updated(mine);
  }

  function add(mine, next, atStart) {
    begin(exchange([], next, atStart ? mine.firstChild : null, mine));
    touch(mine);
    updated(mine);
  }

  // Replace the elements matching `target` with those of `got`. False when it
  // has none of them.
  function patch(got, target, typing) {
    let done = false;
    for (const selector of target.split(",").map((s) => s.trim()).filter(Boolean)) {
      const mine = find(selector);
      if (!mine) {
        console.error(`This page has no "${selector}" to update`);
        continue;
      }
      const fresh = find(selector, got.doc);
      if (fresh) replaceWith(mine, [fresh], typing);
      else if (!got.isPage) fill(mine, got.doc.childNodes, typing);
      else continue;
      done = true;
    }
    return done;
  }

  // Add the content of `target` in `got` to the end of `target` here. The
  // "more" link that asked for it becomes the next one, or goes away.
  function append(got, target, link) {
    const mine = find(target);
    if (!mine) return false;
    const fresh = find(target, got.doc);
    if (!fresh && got.isPage) return false;
    const next = [...got.doc.querySelectorAll("[data-append]")].find((el) => el.dataset.append === target);
    if (next) next.remove();
    const inside = mine.contains(link);
    if (!inside) next ? replaceWith(link, [next]) : link.remove();
    else link.remove();
    add(mine, (fresh || got.doc).childNodes);
    if (inside && next) add(mine, [next]);
    return true;
  }

  // The latest request for each target wins.
  const turns = {};

  // options: target, body, form, element (the submitted form), link (of an
  // append), search, quiet
  async function update(url, options) {
    const { target, form, element } = options;
    const turn = (turns[target] = (turns[target] || 0) + 1);
    const page = window.__chyPage;
    const isPost = options.body !== undefined;
    const waiting = options.link || find(target);
    if (waiting) waiting.setAttribute("aria-busy", "true");
    if (isPost) sendingForms++;
    try {
      const answer = await request(url, { body: options.body });
      if (!answer) return;
      if (!isHtml(answer.res)) {
        if (answer.isPost) return await showOther(answer.res);
        return location.assign(answer.url);
      }
      const opened = await open(answer.res);
      if (page !== window.__chyPage || turn !== turns[target]) return opened.stop();
      const got = read(opened.html);
      const wasActive = document.activeElement;

      if (options.link) {
        if (!answer.res.ok || !append(got, target, options.link)) return await showAnswer(answer, opened, {});
        showToasts(got.doc);
        opened.follow();
        return;
      }
      const failed = Boolean(got.doc.querySelector("[data-failed]"));
      // A form outside of the target shows its messages, or is empty again.
      const outside = element && !find(target)?.contains(element);
      const again = outside && got.isPage && sameForm(element, got.doc);
      const lost = failed && outside && !again;
      const dialog = element && element.closest("dialog[open]");
      if (lost || (got.isPage && !answer.res.ok) || !patch(got, target, Boolean(options.search))) {
        return await showAnswer(answer, opened, { form, element });
      }
      if (again && element.isConnected) replaceWith(element, [again]);
      showToasts(got.doc);
      opened.follow();
      if (form) refill(form);
      if (got.isPage && !answer.isPost && !form) {
        const to = addressOf(answer);
        saveScroll();
        setUrl(to, options.search || to.pathname + to.search === here);
        document.title = got.doc.title;
      }
      if (element) {
        const after = document.querySelector(failed ? "[aria-invalid=true]" : "[autofocus]");
        if (failed && after) after.focus();
        else if (!wasActive.isConnected && find(target)) {
          const twin = twinOf(wasActive, [find(target)]);
          if (twin) twin.focus({ preventScroll: true });
        }
        if (!failed && element.isConnected) resetForm(element);
        if (!failed && dialog) dialog.close();
      }
    } catch (e) {
      if (page !== window.__chyPage || turn !== turns[target]) return;
      if (!isPost && !options.search) return location.assign(url);
      console.error(e);
      tellFailure();
    } finally {
      if (isPost) sendingForms--;
      if (waiting && turn === turns[target]) waiting.removeAttribute("aria-busy");
    }
  }

  // The same form in another page: by id, or by where it is sent.
  function sameForm(form, doc) {
    if (idOf(form)) return doc.querySelector(`#${CSS.escape(idOf(form))}`);
    const alike = (page) => [...page.querySelectorAll("form")].filter((f) => f.getAttribute("action") === form.getAttribute("action"));
    const [mine, others] = [alike(document), alike(doc)];
    return mine.length === others.length ? others[mine.indexOf(form)] : null;
  }

  // What a link or form updates: its own attribute, or that of an area it is in.
  function targetOf(el) {
    const holder = el.closest("[data-update]");
    if (!holder || (holder !== el && holder.matches("form, a, [data-live], [data-load]"))) return "";
    return holder.dataset.update;
  }

  // ---- content that loads by itself ----

  const seen = new IntersectionObserver(
    (entries) => {
      for (const { isIntersecting, target } of entries) {
        if (!isIntersecting) continue;
        seen.unobserve(target);
        load(target);
      }
    },
    { rootMargin: "300px" },
  );

  async function load(el) {
    const url = el.dataset.load || el.getAttribute("href");
    if (!url || !el.isConnected) return;
    el.setAttribute("aria-busy", "true");
    try {
      const answer = await request(url, { background: true });
      if (!answer || !answer.res.ok || !isHtml(answer.res)) throw new Error(`${url} answered ${answer ? answer.res.status : "with another site"}`);
      const opened = await open(answer.res);
      const got = read(opened.html);
      if (!el.isConnected) return opened.stop();
      if (el.dataset.append) {
        if (!append(got, el.dataset.append, el)) throw new Error(`${url} has no "${el.dataset.append}"`);
      } else {
        const fresh = idOf(el) && got.doc.querySelector(`#${CSS.escape(idOf(el))}`);
        if (got.isPage && !fresh) throw new Error(`${url} is a whole page: answer with a part, or give the element an id that the page has too`);
        if (fresh) fresh.removeAttribute("data-load");
        replaceWith(el, fresh ? [fresh] : got.doc.childNodes);
      }
      opened.follow();
    } catch (e) {
      console.error("data-load:", e.message);
      el.setAttribute("data-failed-load", "");
    } finally {
      el.removeAttribute("aria-busy");
    }
  }

  // One connection for each address, closed when its last element is gone.
  const streams = new Map();
  function closeStreams() {
    for (const [url, source] of streams) {
      if ([...document.querySelectorAll("[data-live]")].some((el) => el.dataset.live === url)) continue;
      source.close();
      streams.delete(url);
    }
  }

  function listen(url) {
    if (streams.has(url)) return;
    if (!isOurSite(new URL(url, location.href))) return console.error(`data-live: ${url} is on another site`);
    const source = new EventSource(url);
    streams.set(url, source);
    const each = (f) => document.querySelectorAll("[data-live]").forEach((el) => el.dataset.live === url && f(el));
    const part = (html) => read(html).doc.childNodes;
    source.addEventListener("message", (e) => each((el) => fill(el, part(e.data), true)));
    source.addEventListener("append", (e) => each((el) => add(el, part(e.data))));
    source.addEventListener("prepend", (e) => each((el) => add(el, part(e.data), true)));
    source.addEventListener("toast", (e) => toast(e.data));
    let refreshes = false;
    source.addEventListener("refresh", () => {
      refreshes = true;
      each(refreshPart);
    });
    // What was sent while the connection was lost is fetched after it.
    let lost = false;
    source.addEventListener("error", () => (lost = true));
    source.addEventListener("open", () => {
      if (lost && refreshes) each(refreshPart);
      lost = false;
    });
  }

  const refreshing = new Set();
  function refreshPart(el) {
    if (livePage) return refreshLive();
    if (!idOf(el)) return console.error("An element with data-live or chy:poll needs an id", el);
    refreshing.add(idOf(el));
    clearTimeout(refreshPart.timer);
    refreshPart.timer = setTimeout(refreshNow, 50);
  }
  async function refreshNow() {
    if (sendingForms || root.hasAttribute("data-loading")) {
      refreshPart.timer = setTimeout(refreshNow, 100);
      return;
    }
    const ids = [...refreshing];
    refreshing.clear();
    const page = window.__chyPage;
    const address = here;
    try {
      const answer = await request(address, { background: true });
      if (!answer || !answer.res.ok || !isHtml(answer.res)) return;
      const opened = await open(answer.res);
      const got = read(opened.html);
      if (page !== window.__chyPage || address !== here) return opened.stop();
      for (const name of ids) {
        const [mine, fresh] = [document.getElementById(name), got.doc.querySelector(`#${CSS.escape(name)}`)];
        if (mine && fresh) replaceWith(mine, [fresh], true);
      }
      opened.follow();
      showToasts(got.doc);
    } catch (e) {
      console.error(e);
    }
  }

  // Start the loading and live elements of new content.
  function scan(nodes, skip = () => false) {
    for (const el of all(nodes, "[data-load]")) if (!skip(el)) seen.observe(el);
    for (const el of all(nodes, "[data-live]")) if (!skip(el)) listen(el.dataset.live);
    closeStreams();
    if (!polling && document.querySelector("[chy\\:poll]")) polling = setInterval(poll, 1000);
    drawTabs(nodes);
    drawTheme();
  }

  // ---- search as you type ----

  const typing = new WeakMap();
  document.addEventListener("input", (event) => {
    const field = event.target;
    if (!(field instanceof Element) || !field.dataset.search) return;
    clearTimeout(typing.get(field));
    const wait = field.matches("select, [type=checkbox], [type=radio]") ? 0 : 250;
    typing.set(field, setTimeout(() => search(field), wait));
  });

  function search(field) {
    if (!field.isConnected) return;
    const form = field.form;
    const isGet = form && (form.getAttribute("method") || "get").toLowerCase() === "get";
    const url = new URL((isGet && form.getAttribute("action")) || location.href, location.href);
    const values = isGet ? [...new FormData(form)] : [[field.name || "q", field.type === "checkbox" && !field.checked ? "" : field.value]];
    for (const name of new Set(isGet ? [...form.elements].map((el) => el.name) : [field.name || "q"])) url.searchParams.delete(name);
    url.searchParams.delete("page");
    for (const [name, value] of values) if (typeof value === "string" && value !== "") url.searchParams.append(name, value);
    url.hash = "";
    update(url, { target: field.dataset.search, search: true });
  }

  // ---- answers that are not pages ----

  // `filename*=UTF-8''%E0%A4%A8.txt` has any letter, and goes before `filename="_.txt"`.
  function fileName(header) {
    const [, encoded] = /(?:^|;)\s*filename\*\s*=\s*UTF-8'[^']*'([^;\s]+)/i.exec(header) || [];
    try {
      if (encoded) return decodeURIComponent(encoded);
    } catch (_) {
      // Not encoded well: the plain name is next.
    }
    const [, quoted, plain] = /(?:^|;)\s*filename\s*=\s*(?:"((?:[^"\\]|\\.)*)"|([^;\s]+))/i.exec(header) || [];
    return quoted !== undefined ? quoted.replace(/\\(.)/g, "$1") : plain || "";
  }

  // A form answered with something that is not a page.
  async function showOther(res) {
    if (/^attachment/i.test(res.headers.get("content-disposition") || "")) {
      const a = document.createElement("a");
      a.href = URL.createObjectURL(await res.blob());
      a.download = fileName(res.headers.get("content-disposition"));
      a.click();
      setTimeout(() => URL.revokeObjectURL(a.href), 60000);
    } else if (res.status !== 204) {
      const pre = document.createElement("pre");
      pre.textContent = await res.text();
      document.body.replaceChildren(pre);
    }
  }

  function tellFailure(message = "Could not reach the server. Please try again.") {
    toast(message, "error");
    document.dispatchEvent(new CustomEvent("chy:error"));
  }

  // ---- live pages ----

  // On a live page, `chy:click="add(1)"` calls `add` on the server, and the
  // page changes to the HTML that comes back.

  // Ask first, for `chy:confirm="Delete this?"` on a button, a link or a form.
  for (const type of ["click", "submit"]) {
    const ask = (event) => {
      const el = event.target.closest && event.target.closest("[chy\\:confirm]");
      if (!el || el instanceof HTMLFormElement !== (type === "submit")) return;
      // Sent again with its passkey: that was asked before.
      if (type === "submit" && el.hasAttribute("chy:passkey") && el.querySelector("[name=credential]")?.value) return;
      if (confirm(el.getAttribute("chy:confirm") || "Are you sure?")) return;
      event.preventDefault();
      event.stopImmediatePropagation();
    };
    document.addEventListener(type, ask, true);
  }

  // ---- passkeys ----

  // `<form chy:passkey="/passkey/options">` gets the options from there, asks
  // for the fingerprint or face, and sends the answer as the field `credential`.
  const toBytes = (text) => Uint8Array.from(atob(text.replace(/-/g, "+").replace(/_/g, "/")), (c) => c.charCodeAt(0));
  const toText = (buffer) =>
    btoa(Array.from(new Uint8Array(buffer), (b) => String.fromCharCode(b)).join("")).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "");

  async function askPasskey(options) {
    const key = options.publicKey;
    key.challenge = toBytes(key.challenge);
    for (const list of [key.allowCredentials, key.excludeCredentials]) for (const c of list || []) c.id = toBytes(c.id);
    if (key.user) key.user.id = toBytes(key.user.id);
    const made = await navigator.credentials[key.user ? "create" : "get"]({ publicKey: key });
    const response = {};
    for (const name of ["clientDataJSON", "attestationObject", "authenticatorData", "signature", "userHandle"]) {
      if (made.response[name]) response[name] = toText(made.response[name]);
    }
    return JSON.stringify({ id: made.id, rawId: toText(made.rawId), type: made.type, response });
  }

  const PASSKEY_PROBLEMS = {
    NotAllowedError: "No passkey was used. Please try again.",
    InvalidStateError: "This device already has a passkey for your account.",
    SecurityError: "Passkeys do not work on this address.",
    NotSupportedError: "This device cannot make a passkey.",
  };

  async function fillPasskey(form, field) {
    if (!window.PublicKeyCredential) throw new Error("Passkeys need a newer browser and a secure address (https).");
    const token = form.querySelector("[name=_token]");
    const headers = { Accept: "application/json", ...(token && { "X-CSRF-Token": token.value }) };
    const res = await fetch(form.getAttribute("chy:passkey"), { method: "POST", headers });
    const body = await res.json().catch(() => ({}));
    if (!res.ok || !body.publicKey) throw new Error((body.error && body.error.message) || "Could not start. Please try again.");
    field.value = await askPasskey(body);
  }

  document.addEventListener(
    "submit",
    async (event) => {
      const form = event.target;
      if (!form.hasAttribute("chy:passkey")) return;
      let field = form.querySelector("[name=credential]");
      if (field && field.value) return void setTimeout(() => (field.value = ""));
      event.preventDefault();
      event.stopImmediatePropagation();
      if (form.hasAttribute("aria-busy")) return;
      if (!field) {
        field = Object.assign(document.createElement("input"), { type: "hidden", name: "credential" });
        form.append(field);
      }
      form.setAttribute("aria-busy", "true");
      try {
        await fillPasskey(form, field);
      } catch (e) {
        toast(PASSKEY_PROBLEMS[e.name] || e.message, "error");
      }
      form.removeAttribute("aria-busy");
      if (field.value) form.requestSubmit(event.submitter);
    },
    true,
  );

  // The state of the page, encrypted, as the server sent it. Calls wait for
  // each other, because each needs the state the one before it left.
  function openLive(data) {
    document.getElementById("chy-live")?.remove();
    if (!data) return (livePage = null);
    const values = JSON.parse(data.values);
    // known: the values the server has, or gets with a waiting call.
    livePage = { state: data.state, values, known: { ...values }, calls: [], busy: false };
    for (const el of inputs()) write(el, values[model(el).name]);
  }

  // `chy:model="title"`, or `chy:model.live="title"` to send while typing.
  function model(el) {
    const attr = [...el.attributes].find((a) => a.name === "chy:model" || a.name.startsWith("chy:model."));
    return attr && { name: attr.value.trim(), live: attr.name.endsWith(".live") };
  }
  const inputs = () => [...document.querySelectorAll("input, select, textarea")].filter(model);
  const isCheck = (el) => el instanceof HTMLInputElement && ["checkbox", "radio"].includes(el.type);
  const selected = (el) => [...el.selectedOptions].map((o) => o.value);
  const raw = (el) => (isCheck(el) ? el.checked : el.multiple ? selected(el).join("\n") : el.value);

  function write(el, value) {
    if (value === undefined || el.type === "file") return;
    if (el.type === "checkbox") el.checked = Array.isArray(value) ? value.map(String).includes(el.value) : !!value;
    else if (el.type === "radio") el.checked = String(value) === el.value;
    else if (el.multiple) for (const o of el.options) o.selected = (value || []).map(String).includes(o.value);
    else if (el.value !== String(value ?? "")) el.value = value ?? "";
  }

  // What the user changed that the server does not know.
  function changes() {
    const plain = (v) => JSON.stringify(Array.isArray(v) ? v.map(String) : String(v ?? ""));
    const same = (a, b) => b !== undefined && plain(a) === plain(b);
    const now = {};
    for (const el of inputs()) {
      const { name } = model(el);
      const list = Array.isArray(livePage.known[name]);
      if (el.type === "file") console.error("chy:model does not work with files. Use a normal form.");
      else if (el.type === "radio") el.checked && (now[name] = el.value);
      else if (el.type === "checkbox" && !list) now[name] = el.checked;
      else if (el.type === "checkbox") (now[name] ||= []).push(...(el.checked ? [el.value] : []));
      else {
        // Of several inputs for one field, the one that was changed counts.
        const value = el.multiple ? selected(el) : el.value;
        if (!(name in now) || !same(value, livePage.known[name])) now[name] = value;
      }
    }
    return Object.fromEntries(Object.entries(now).filter(([name, value]) => !same(value, livePage.known[name])));
  }

  // `move(5, 'done')` → ["move", [5, "done"]]
  function parseCall(text) {
    const [, name, args = ""] = /^\s*(\w+)\s*(?:\((.*)\))?\s*$/s.exec(text) || [];
    try {
      const quoted = /"(?:[^"\\]|\\.)*"|'((?:[^'\\]|\\.)*)'/gs;
      const json = args.replace(quoted, (all, inner) => (inner === undefined ? all : JSON.stringify(inner.replace(/\\(.)/gs, "$1"))));
      if (name) return [name, JSON.parse(`[${json}]`)];
    } catch (_) {}
    console.error(`"${text}" is not a call. Write it like delete(5) or rename(5, 'New name').`);
  }

  const seenNow = () => new Map(inputs().map((input) => [input, raw(input)]));

  function act(call, el, button) {
    if (!livePage) return console.error("chy: directives like chy:click work in live pages only.");
    // What is typed now belongs to this call, also when it has to wait.
    const set = changes();
    if (!call && !Object.keys(set).length) return;
    Object.assign(livePage.known, set);
    livePage.calls.push({ call, el, button, set, seen: seenNow() });
    if (!livePage.busy) return runCalls(livePage);
  }

  // Show the page as it is now, without sending what is being typed.
  function refreshLive() {
    if (livePage.calls.some((job) => job.quiet)) return;
    livePage.calls.push({ call: null, set: {}, seen: seenNow(), quiet: true });
    if (!livePage.busy) return runCalls(livePage);
  }

  // `chy:loading` elements are shown during every call, and
  // `chy:loading="save"` during those of one action or field.
  function showLoading({ call, set, button }) {
    if (button) button.setAttribute("aria-busy", "true");
    for (const el of document.querySelectorAll("[chy\\:loading]")) {
      const name = el.getAttribute("chy:loading").trim();
      if (!name || (call && call[0] === name) || name in set) el.toggleAttribute("data-loading", true);
    }
  }
  function hideLoading({ button }) {
    if (button) button.removeAttribute("aria-busy");
    document.querySelectorAll("[chy\\:loading][data-loading]").forEach((el) => el.removeAttribute("data-loading"));
  }

  async function runCalls(page) {
    page.busy = true;
    while (page === livePage && page.calls.length) {
      const job = page.calls.shift();
      const { el, quiet } = job;
      let timer;
      if (!quiet) {
        root.toggleAttribute("data-loading", true);
        // A quick answer does not flicker.
        timer = setTimeout(showLoading, 120, job);
        sendingForms++;
        forgetPrefetched();
      }
      if (el) el.toggleAttribute("data-loading", true);
      try {
        await callServer(page, job);
      } catch (e) {
        console.error(e);
        if (page === livePage && !quiet) {
          undoCheck(el);
          tellFailure();
        }
      }
      if (!quiet) sendingForms--;
      clearTimeout(timer);
      hideLoading(job);
      if (el) el.removeAttribute("data-loading");
      page.known = Object.assign({}, page.values, ...page.calls.map((c) => c.set));
      if (!visiting) root.removeAttribute("data-loading");
    }
    page.busy = false;
  }

  async function callServer(page, job) {
    const { call, el, set, seen, quiet } = job;
    const token = /(?:^|; )chy_csrf=([^;]*)/.exec(document.cookie);
    const res = await fetch(location.pathname + location.search, {
      method: "POST",
      headers: { accept: "application/json", "content-type": "application/json", "x-chy-nav": "1", "x-chy-live": "1", "x-csrf-token": token ? token[1] : "" },
      body: JSON.stringify({ state: page.state, set, call }),
    });
    const body = await res.text();
    if (page !== livePage) return;
    const target = res.headers.get("x-chy-location");
    if (target) {
      const next = new URL(target, res.url);
      return next.origin === location.origin ? visit(next, { redirected: true }) : leave(next);
    }
    if (res.status === 401 || res.status === 419) {
      // Logged out, or the page is too old: open it again with what was typed.
      const typed = Object.assign(changes(), set);
      await visit(new URL(location.href), { keep: true });
      if (!livePage) return;
      for (const input of inputs()) write(input, typed[model(input).name]);
      if (!quiet) toast("This page was out of date and has been refreshed. Please try again.", "error");
      return;
    }
    if (!res.ok) {
      let message;
      try {
        message = JSON.parse(body).error.message;
      } catch (_) {}
      console.error(`${call ? call[0] : "The page"} failed: ${message || res.status}`);
      if (quiet) return;
      undoCheck(el);
      return tellFailure(message || "Something went wrong. Please try again.");
    }

    const doc = parse(body);
    const at = content(doc);
    if (!at) return location.reload();
    showToasts(doc);
    const next = split(between(at.start, at.end));
    if (!next.live) return location.reload();
    const unsent = quiet ? changes() : {};
    page.state = next.live.state;
    page.values = JSON.parse(next.live.values);
    const focused = document.activeElement;
    const added = morphPage(next);
    if (focused !== document.activeElement && focused.isConnected) focused.focus({ preventScroll: true });
    // Leave alone what the user typed while waiting.
    for (const input of inputs()) {
      const [now, { name }] = [raw(input), model(input)];
      if ((seen.has(input) && seen.get(input) !== now) || name in unsent) continue;
      write(input, page.values[name]);
      for (const c of page.calls) if (c.seen.get(input) === now) c.seen.set(input, raw(input));
    }
    showHead(doc);
    added.forEach(begin);
    scan([document.body]);
    added.forEach((part) => part.nodes.forEach((n) => n.nodeType === Node.ELEMENT_NODE && n.isConnected && updated(n)));
    if (el instanceof HTMLFormElement) {
      const failed = next.live.failed !== undefined;
      if (failed) el.querySelector("[aria-invalid=true]")?.focus();
      else el.closest("dialog[open]")?.close();
    }
  }

  const undoCheck = (el) => el && isCheck(el) && !model(el) && (el.checked = el.defaultChecked);

  // Bring the page to `next`. The layout only gets what the server changed.
  function morphPage(next) {
    const { start, end } = content(document);
    const added = [];
    const fresh = [];
    const here = between(start, end);
    if (mark && shown && shown.name === next.name && tend(here, [...shown.box.childNodes], [...next.box.childNodes], end.parentNode, added)) {
      morphAll(mark.end.parentNode, mark.start.nextSibling, mark.end, next.inside, fresh);
    } else {
      const whole = document.importNode(next.box, true);
      const place = marks(whole);
      if (place) place.end.before(...next.inside);
      morphAll(end.parentNode, start.nextSibling, end, [...whole.childNodes], fresh);
      mark = marks(document.body);
    }
    shown = next;
    touched.clear();
    return [...added, { nodes: fresh, skip: () => false }];
  }

  // Change elements to those of `next`, keeping the ones that are in both,
  // with their focus and listeners. `chy:key` or `id` say which is which in
  // lists that change their order.
  const keyOf = (n) => (n.nodeType === Node.ELEMENT_NODE && (n.getAttribute("chy:key") || idOf(n))) || null;
  const alike = (a, b) => a.nodeName === b.nodeName && keyOf(a) === keyOf(b) && (a.nodeName === "FORM" || a.type === b.type);

  function morphAll(parent, at, end, next, added) {
    const keyed = new Map();
    for (let n = at; n !== end; n = n.nextSibling) if (keyOf(n)) keyed.set(keyOf(n), n);
    for (const node of next) {
      const key = keyOf(node);
      let old = null;
      if (key) {
        old = keyed.get(key);
        keyed.delete(key);
        if (old && !alike(old, node)) old = null;
      } else {
        for (old = at; old !== end && !alike(old, node); ) old = old.nextSibling;
        if (old === end) old = null;
      }
      if (old) {
        if (old === at) at = at.nextSibling;
        else parent.insertBefore(old, at);
        morph(old, node, added);
      } else {
        const copy = document.importNode(node, true);
        parent.insertBefore(copy, at);
        added.push(copy);
      }
    }
    while (at !== end) {
      const gone = at;
      at = at.nextSibling;
      gone.remove();
    }
  }

  // What the user opened or chose is not in the HTML of the server.
  const isChosen = (el, name) =>
    (name === "open" && el.matches("details, dialog")) ||
    (["aria-selected", "tabindex"].includes(name) && el.matches("[data-tab]")) ||
    (name === "aria-pressed" && el.matches("[data-theme-toggle]")) ||
    (name === "hidden" && el.id && document.querySelector(`[data-tab="#${CSS.escape(el.id)}"]`) !== null);

  function morph(old, next, added) {
    if (old.nodeType !== Node.ELEMENT_NODE) {
      if (old.data !== next.data) old.data = next.data;
      return;
    }
    if (old.hasAttribute("chy:ignore") || next.hasAttribute("chy:ignore") || old.matches("[data-keep][id]")) return;
    const changed = (name) => old.getAttribute(name) !== next.getAttribute(name);
    const [value, checked, chosen] = ["value", "checked", "selected"].map(changed);
    const text = old instanceof HTMLTextAreaElement && old.defaultValue !== next.defaultValue;
    for (const { name } of [...old.attributes]) if (!next.hasAttribute(name) && !isChosen(old, name)) old.removeAttribute(name);
    for (const attr of next.attributes) if (changed(attr.name) && !isChosen(old, attr.name)) old.setAttributeNode(document.importNode(attr));
    // What is in it belongs to React.
    if (components.has(old)) return;
    if (old instanceof HTMLTemplateElement) return void (old.innerHTML = next.innerHTML);
    morphAll(old, old.firstChild, null, [...next.childNodes], added);
    if (old instanceof HTMLInputElement) {
      if (value && old.type !== "file") old.value = next.getAttribute("value") ?? "";
      if (checked || old.hasAttribute("chy:click")) old.checked = next.hasAttribute("checked");
    }
    if (chosen && old instanceof HTMLOptionElement) old.selected = next.hasAttribute("selected");
    if (text) old.value = next.defaultValue;
  }

  document.addEventListener("click", (event) => {
    const el = event.target.closest && event.target.closest("[chy\\:click]");
    if (!el || event.defaultPrevented) return;
    if (!isCheck(el)) event.preventDefault();
    const call = parseCall(el.getAttribute("chy:click"));
    if (call) act(call, el, el instanceof HTMLButtonElement && el);
  });

  document.addEventListener("submit", (event) => {
    const form = event.target;
    if (event.defaultPrevented || !form.hasAttribute("chy:submit")) return;
    event.preventDefault();
    const waiting = livePage && livePage.calls.some((c) => c.el === form);
    const call = parseCall(form.getAttribute("chy:submit"));
    if (call && !waiting && !form.hasAttribute("data-loading")) act(call, form, event.submitter);
  });

  let sendTyped;
  document.addEventListener("input", (event) => {
    const field = event.target;
    const to = field instanceof Element && field.matches("input, select, textarea") && model(field);
    if (!to || !to.live) return;
    clearTimeout(sendTyped);
    const isText = !isCheck(field) && !field.matches("select");
    sendTyped = setTimeout(() => livePage && act(null), isText ? 250 : 0);
  });

  // ---- refreshing every few seconds ----

  // `chy:poll="5s"`: on a live page `render` runs again, and on other pages
  // the element is fetched again. Nothing is sent while the tab is hidden.
  const polled = new WeakMap();
  let polling = null;
  function poll() {
    if (document.hidden) return;
    const now = Date.now();
    let due = false;
    for (const el of document.querySelectorAll("[chy\\:poll]")) {
      const [, count, unit] = /^\s*(\d+)(s|m)\s*$/.exec(el.getAttribute("chy:poll")) || [];
      if (!Number(count)) continue;
      if (!polled.has(el)) polled.set(el, now);
      // The timer is never exact.
      if (now - polled.get(el) < count * (unit === "m" ? 60000 : 1000) - 100) continue;
      polled.set(el, now);
      due = true;
      if (!livePage) refreshPart(el);
    }
    if (due && livePage && !livePage.busy) refreshLive();
  }
  document.addEventListener("visibilitychange", poll);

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
    const area = button && button.dataset.update !== undefined ? button.dataset.update : targetOf(form);
    if (method === "get") {
      url.search = new URLSearchParams(fields);
      return area ? update(url, { target: area }) : visit(url);
    }
    sending.add(form);
    if (button) button.setAttribute("aria-busy", "true");
    const options = {
      body: enctype === "multipart/form-data" ? data : new URLSearchParams(fields),
      form: { action: form.getAttribute("action"), data: [...data] },
    };
    await (area ? update(url, { ...options, target: area, element: form }) : visit(url, { ...options, element: form }));
    if (button) button.removeAttribute("aria-busy");
    sending.delete(form);
  });

  // ---- links ----

  // Whether we can fetch what this link opens.
  function isPageLink(a) {
    if (!(a instanceof HTMLAnchorElement) || a.hasAttribute("download") || a.closest("[data-reload]")) return false;
    return (!a.target || a.target === "_self") && a.origin === location.origin;
  }

  document.addEventListener("click", (event) => {
    if (event.defaultPrevented || event.button || event.metaKey || event.ctrlKey || event.shiftKey || event.altKey) return;
    const a = event.target.closest && event.target.closest("a[href]");
    if (!isPageLink(a)) return;
    const url = new URL(a.href);
    if (a.dataset.append) {
      event.preventDefault();
      if (a.getAttribute("aria-busy") !== "true") update(url, { target: a.dataset.append, link: a });
      return;
    }
    const target = targetOf(a);
    if (target) {
      event.preventDefault();
      return update(url, { target });
    }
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

  // ---- fetching a page before the click ----

  // Links that do something should be forms, but some are not.
  const ACTS = /log-?out|sign-?out|delete|remove|destroy|unsubscribe/i;
  let resting = 0;

  function prefetch(a) {
    const url = new URL(a.href);
    const key = url.pathname + url.search;
    if (key === here || ACTS.test(key) || a.closest("[data-no-prefetch]") || a.dataset.append) return;
    if (sendingForms || (navigator.connection && navigator.connection.saveData)) return;
    const known = prefetched.get(key);
    if (known && Date.now() - known.at < FRESH) return;
    for (const [old, p] of prefetched) if (Date.now() - p.at >= FRESH) {
      p.abort.abort();
      prefetched.delete(old);
    }
    const abort = new AbortController();
    const headers = { accept: "text/html", "x-chy-nav": "1", "x-chy-prefetch": "1" };
    const response = send(url, { headers, signal: abort.signal }).then((res) => (res.ok ? res : null), () => null);
    prefetched.set(key, { at: Date.now(), response, abort });
  }

  document.addEventListener("pointerover", (event) => {
    clearTimeout(resting);
    const a = event.target.closest && event.target.closest("a[href]");
    if (event.pointerType === "mouse" && isPageLink(a)) resting = setTimeout(() => prefetch(a), 65);
  });
  document.addEventListener("pointerdown", (event) => {
    const a = event.target.closest && event.target.closest("a[href]");
    if (!event.button && isPageLink(a)) prefetch(a);
  });

  // ---- toasts ----

  // kind: "success", "error" or "info"
  function toast(message, kind = "info") {
    let box = document.getElementById("chy-toasts");
    if (!box) {
      box = document.createElement("div");
      box.id = "chy-toasts";
      box.setAttribute("aria-live", "polite");
      box.popover = "manual";
      document.body.append(box);
    }
    const el = document.createElement("div");
    el.dataset.toast = kind;
    if (kind === "error") el.setAttribute("role", "alert");
    el.textContent = message;
    const close = () => {
      el.remove();
      if (!box.children.length && box.matches(":popover-open")) box.hidePopover();
    };
    el.addEventListener("click", close);
    box.append(el);
    // Shown again, it is above dialogs too.
    try {
      if (box.matches(":popover-open")) box.hidePopover();
      box.showPopover();
    } catch (_) {}
    setTimeout(close, kind === "error" ? 8000 : 4000);
  }

  // The server writes messages into the page; show them as toasts.
  function showToasts(doc) {
    for (const el of doc.querySelectorAll("[data-toast]")) {
      if (el.closest("#chy-toasts")) continue;
      toast(el.textContent, el.dataset.toast || "info");
      el.remove();
    }
  }

  // ---- dialogs, menus, tabs and dark mode ----

  document.addEventListener("click", (event) => {
    const at = event.target;
    if (!(at instanceof Element)) return;
    const open = at.closest("[data-open]");
    if (open) {
      const dialog = find(open.dataset.open);
      if (dialog instanceof HTMLDialogElement && !dialog.open) dialog.showModal();
    }
    const close = at.closest("[data-close]");
    if (close) close.closest("dialog")?.close();
    // The dialog itself is only hit outside of its content.
    if (at.matches("dialog[data-dismiss][open]")) {
      const box = at.getBoundingClientRect();
      const inside = event.clientX >= box.left && event.clientX <= box.right && event.clientY >= box.top && event.clientY <= box.bottom;
      if (!inside) at.close();
    }
    for (const menu of document.querySelectorAll("details[data-menu][open]")) {
      const item = at.closest("a, button");
      if (!menu.contains(at) || (item && !at.closest("summary"))) menu.open = false;
    }
    const tab = at.closest("[data-tab]");
    if (tab) selectTab(tab);
    if (at.closest("[data-theme-toggle]")) setTheme(isDark() ? "light" : "dark");
  });

  const tabsOf = (list) => [...list.querySelectorAll("[data-tab]")].filter((t) => t.closest("[data-tabs]") === list);

  function selectTab(tab) {
    const list = tab.closest("[data-tabs]");
    if (!list) return;
    for (const other of tabsOf(list)) {
      const on = other === tab;
      other.setAttribute("aria-selected", String(on));
      other.tabIndex = on ? 0 : -1;
      const panel = find(other.dataset.tab);
      if (panel) panel.hidden = !on;
    }
  }

  function drawTabs(nodes) {
    for (const list of all(nodes, "[data-tabs]")) {
      const tabs = tabsOf(list);
      const chosen = tabs.find((t) => t.getAttribute("aria-selected") === "true") || tabs[0];
      if (chosen) selectTab(chosen);
    }
  }

  document.addEventListener("keydown", (event) => {
    if (event.key === "Escape") {
      const menu = document.querySelector("details[data-menu][open]");
      if (menu) {
        menu.open = false;
        menu.querySelector("summary")?.focus();
      }
    }
    const step = { ArrowRight: 1, ArrowLeft: -1 }[event.key];
    const tab = step && event.target.closest && event.target.closest("[data-tab]");
    const list = tab && tab.closest("[data-tabs]");
    if (!list) return;
    event.preventDefault();
    const tabs = tabsOf(list);
    const next = tabs[(tabs.indexOf(tab) + step + tabs.length) % tabs.length];
    selectTab(next);
    next.focus();
  });

  // The choice is a cookie, so the server writes it into the page (`theme`)
  // and a dark page never starts light.
  const isDark = () => (root.dataset.theme ? root.dataset.theme === "dark" : matchMedia("(prefers-color-scheme: dark)").matches);
  function setTheme(theme) {
    root.dataset.theme = theme;
    document.cookie = `chy_theme=${theme}; path=/; max-age=31536000; samesite=lax`;
    drawTheme();
  }
  function drawTheme() {
    for (const el of document.querySelectorAll("[data-theme-toggle]")) el.setAttribute("aria-pressed", String(isDark()));
  }
  // Pages saved as files do not have it.
  const chosen = /(?:^|; )chy_theme=(dark|light)/.exec(document.cookie);
  if (chosen && !root.dataset.theme) root.dataset.theme = chosen[1];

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
      return to.origin === location.origin ? visit(to) : leave(to);
    },
    refresh: () => (livePage ? refreshLive() : visit(new URL(location.href), { keep: true })),
    toast,
    // For `dev.js`, which has brought the page to `doc` and put `nodes` in it.
    updated: (doc, nodes) => {
      const { start, end } = content(doc);
      shown = split(between(start, end));
      bodyClass = doc.body.className;
      begin({ nodes, skip: () => false });
      nodes.filter((n) => n.nodeType === Node.ELEMENT_NODE && n.isConnected).forEach(updated);
      // What was changed on the page is in its state.
      if (livePage) refreshLive();
    },
  };

  // ---- start ----
  openLive(shown && shown.live);
  startRust([document.body]);
  startReact([document.body]);
  scan([document.body]);
  showToasts(document.body);
  settleFirst();
  // Scripts with `defer` are still to come while the page is being read.
  if (document.readyState === "loading") document.addEventListener("DOMContentLoaded", loaded);
  else loaded();

  // An app with a manifest can be installed, and has a page for no connection.
  if (navigator.serviceWorker && document.querySelector("link[rel=manifest]")) {
    navigator.serviceWorker.register("/_chy/sw.js", { scope: "/" }).catch((e) => console.error(e));
  }
})();
