// Under `chy dev`, before the content of the page: remembers the selectors the
// scripts of the app look for, for `dev.js`.
(() => {
  const dev = (window.__chyDev = { looked: new Set(), quiet: false });
  for (const [type, name, selector] of [
    [Document, "querySelector", (s) => s],
    [Document, "querySelectorAll", (s) => s],
    [Element, "querySelector", (s) => s],
    [Element, "querySelectorAll", (s) => s],
    [Document, "getElementById", (id) => `#${CSS.escape(id)}`],
    [Document, "getElementsByClassName", (names) => `.${String(names).trim().split(/\s+/).map(CSS.escape).join(".")}`],
  ]) {
    const original = type.prototype[name];
    type.prototype[name] = function (what) {
      if (!dev.quiet && (this === document || this.ownerDocument === document) && !dev.looked.has(selector(what))) {
        // The third line is the caller: not our own script, and not the console.
        const caller = new Error().stack.split("\n")[2] || "";
        if (!/\/_chy\/app\.js|<anonymous>:\d/.test(caller)) dev.looked.add(selector(what));
      }
      return original.apply(this, arguments);
    };
  }
})();
