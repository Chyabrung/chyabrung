(() => {
  const clean = (s) => (s || "").replace(/\s+/g, " ").trim();
  const shown = (e) => {
    const r = e.getBoundingClientRect();
    return r.width > 0 && r.height > 0 && getComputedStyle(e).visibility !== "hidden";
  };
  const css = (what) => {
    try {
      return [...document.querySelectorAll(what)];
    } catch {
      return [];
    }
  };
  // The text of a label, without that of a list or button inside it.
  const labels = (e) =>
    [...(e.labels || [])].map((l) => {
      const copy = l.cloneNode(true);
      copy.querySelectorAll("select, textarea, button").forEach((inner) => inner.remove());
      return clean(copy.textContent);
    });
  const names = (e) =>
    [e.innerText, e.tagName === "INPUT" && /^(submit|button|reset)$/.test(e.type) ? e.value : "", e.getAttribute("aria-label"), e.title, e.alt]
      .map(clean)
      .concat(labels(e))
      .filter(Boolean);
  const pick = (list) => list.find(shown);

  const CLICKABLE =
    "a, button, summary, label, input[type=submit], input[type=button], input[type=reset], input[type=checkbox], input[type=radio], [role=button], [role=link], [role=tab], [role=menuitem], [role=option], [role=switch], [onclick]";
  const FIELD = "input:not([type=hidden]), select, textarea, [contenteditable]";

  const clickable = (what) => {
    const all = css(CLICKABLE);
    const text = (e) => e.children.length === 0 && clean(e.innerText) === what;
    return (
      pick(all.filter((e) => names(e).includes(what))) ||
      pick(all.filter((e) => names(e).some((n) => n.includes(what)))) ||
      pick([...document.body.querySelectorAll("*")].filter(text)) ||
      pick(css(what))
    );
  };
  const field = (what) => {
    const all = css(FIELD);
    const is = (e) => [e.name, e.id, e.getAttribute("aria-label"), e.placeholder].includes(what) || labels(e).includes(what);
    const found = all.filter(is);
    return pick(found) || found[0] || css(what)[0];
  };

  return {
    text: () => (document.body ? document.body.innerText : ""),

    ready: () => document.readyState === "complete" && location.href !== "about:blank",

    // Where to click, or why that is not possible yet.
    point(what, kind) {
      let e = kind === "field" ? field(what) : clickable(what);
      if (!e) return { problem: `there is no ${kind === "field" ? "field" : "button, link or element"} ${JSON.stringify(what)}` };
      if (!shown(e) && e.labels) e = pick([...e.labels]) || e;
      if (!shown(e)) return { problem: `${JSON.stringify(what)} is not visible` };
      if (e.disabled) return { problem: `${JSON.stringify(what)} is disabled` };
      e.scrollIntoView({ block: "center", inline: "center", behavior: "instant" });
      const r = e.getClientRects()[0];
      const [x, y] = [r.x + r.width / 2, r.y + r.height / 2];
      const top = document.elementFromPoint(x, y);
      const same = top && (e.contains(top) || top.contains(e) || [...(e.labels || [])].some((l) => l.contains(top)));
      if (!same) return { problem: `${JSON.stringify(what)} is covered by ${top ? top.cloneNode(false).outerHTML : "something"}` };
      return { x, y };
    },

    // Put the cursor in a field and select what is in it. Fields that are not
    // typed in, such as dates, get their value at once.
    focus(what, value) {
      const e = field(what);
      if (!e) return { problem: `there is no field ${JSON.stringify(what)}` };
      if (e.disabled || e.readOnly) return { problem: `the field ${JSON.stringify(what)} can't be changed` };
      if (e.tagName === "SELECT") return { problem: `${JSON.stringify(what)} is a list: use select(..)` };
      if (/^(checkbox|radio)$/.test(e.type)) return { problem: `${JSON.stringify(what)} is a ${e.type}: use check(..) or select(..)` };
      if (e.type === "file") return { problem: `${JSON.stringify(what)} takes a file: use attach(..)` };
      e.scrollIntoView({ block: "center", behavior: "instant" });
      e.focus();
      if (/^(date|time|datetime-local|month|week|color|range)$/.test(e.type)) {
        Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value").set.call(e, value);
        if (e.value !== value) return { problem: `${JSON.stringify(value)} is not a value for ${JSON.stringify(what)}, which is a ${e.type}` };
        e.dispatchEvent(new Event("input", { bubbles: true }));
        e.dispatchEvent(new Event("change", { bubbles: true }));
        return { typed: true };
      }
      if (e.select) e.select();
      else getSelection().selectAllChildren(e);
      document.execCommand("delete");
      return { typed: false };
    },

    checked(what) {
      const e = field(what);
      if (!e) return { problem: `there is no field ${JSON.stringify(what)}` };
      return { checked: e.checked };
    },

    select(what, option) {
      const e = field(what);
      if (e && e.tagName === "SELECT") {
        const o = [...e.options].find((o) => clean(o.text) === option || o.value === option);
        if (!o) return { problem: `${JSON.stringify(what)} has no option ${JSON.stringify(option)}` };
        if (e.disabled || o.disabled) return { problem: `${JSON.stringify(option)} can't be chosen` };
        o.selected = true;
        e.dispatchEvent(new Event("input", { bubbles: true }));
        e.dispatchEvent(new Event("change", { bubbles: true }));
        return {};
      }
      const radio = css("input[type=radio]").find((e) => e.name === what && (e.value === option || labels(e).includes(option)));
      if (!radio) return { problem: `there is no list ${JSON.stringify(what)} with ${JSON.stringify(option)}` };
      if (radio.disabled) return { problem: `${JSON.stringify(option)} can't be chosen` };
      radio.click();
      return {};
    },

    file: (what) => field(what),

    value(what) {
      const e = field(what);
      return e ? { value: "value" in e ? e.value : e.innerText } : { problem: `there is no field ${JSON.stringify(what)}` };
    },

    // What keeps people who can't see the page, or don't use a mouse, from using it.
    barriers() {
      const found = [];
      const say = (e, why) => found.push(`${why}: ${e.cloneNode(false).outerHTML.slice(0, 160)}`);
      const by = (e) => clean((e.getAttribute("aria-labelledby") || "").split(" ").map((id) => document.getElementById(id)?.textContent || "").join(" "));
      const named = (e) => names(e).length > 0 || by(e) || clean(e.textContent) || [...e.querySelectorAll("img[alt], svg title")].some((i) => clean(i.alt || i.textContent));
      const visible = (list) => list.filter((e) => shown(e) && !e.closest("[aria-hidden=true]"));
      if (!document.documentElement.lang) found.push("the page does not say its language: <html lang=\"en\">");
      if (!clean(document.title)) found.push("the page has no <title>");
      visible(css("img")).forEach((e) => e.hasAttribute("alt") || say(e, "a picture without alt text"));
      visible(css("a[href], button, [role=button]")).forEach((e) => named(e) || say(e, "a link or button without a name"));
      visible(css("input:not([type=hidden], [type=submit], [type=button], [type=reset], [type=image]), select, textarea")).forEach(
        (e) => labels(e).some(Boolean) || clean(e.getAttribute("aria-label")) || by(e) || clean(e.title) || say(e, "a field without a label"),
      );
      const ids = new Set();
      css("[id]").forEach((e) => (ids.has(e.id) ? say(e, "an id that is used twice") : ids.add(e.id)));
      return found;
    },
  };
})()
