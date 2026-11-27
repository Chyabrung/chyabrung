// Chyabrung docs: copy buttons, sidebar search, theme toggle, mobile menu, scroll spy.
(function () {
  "use strict";

  // Copy code.
  var check = '<svg viewBox="0 0 24 24" width="16" height="16" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M5 12.5l4.5 4.5L19 7.5"/></svg>';
  document.querySelectorAll(".code .copy").forEach(function (btn) {
    var original = btn.innerHTML;
    btn.addEventListener("click", function () {
      var code = btn.parentElement.querySelector("code");
      var text = Array.prototype.map.call(code.querySelectorAll(".line"), function (l) {
        return l.textContent.replace(/\n$/, "");
      }).join("\n");
      var done = function () {
        btn.classList.add("copied");
        btn.innerHTML = check;
        btn.setAttribute("title", "Copied");
        setTimeout(function () {
          btn.classList.remove("copied");
          btn.innerHTML = original;
          btn.setAttribute("title", "Copy");
        }, 1600);
      };
      if (navigator.clipboard && window.isSecureContext) {
        navigator.clipboard.writeText(text).then(done);
      } else {
        var ta = document.createElement("textarea");
        ta.value = text;
        ta.style.position = "fixed";
        ta.style.opacity = "0";
        document.body.appendChild(ta);
        ta.select();
        try { document.execCommand("copy"); done(); } catch (e) {}
        document.body.removeChild(ta);
      }
    });
  });

  // Theme.
  var root = document.documentElement;
  var themeBtn = document.querySelector("button.theme");
  if (themeBtn) {
    themeBtn.addEventListener("click", function () {
      var dark = root.dataset.theme
        ? root.dataset.theme === "dark"
        : window.matchMedia("(prefers-color-scheme: dark)").matches;
      var next = dark ? "light" : "dark";
      root.dataset.theme = next;
      try { localStorage.setItem("chy-theme", next); } catch (e) {}
    });
  }

  // Mobile navigation.
  var scrim = document.querySelector(".scrim");
  var setNav = function (open) {
    document.body.classList.toggle("nav-open", open);
    if (scrim) scrim.hidden = !open;
  };
  var menu = document.querySelector("button.menu");
  if (menu) menu.addEventListener("click", function () { setNav(!document.body.classList.contains("nav-open")); });
  if (scrim) scrim.addEventListener("click", function () { setNav(false); });

  // Sidebar search.
  var input = document.querySelector(".search input");
  var sections = Array.prototype.slice.call(document.querySelectorAll(".sidebar .section"));
  var noResults = document.querySelector(".no-results");
  var initiallyOpen = sections.map(function (s) { return s.open; });
  var filter = function () {
    var q = input.value.trim().toLowerCase();
    var any = false;
    sections.forEach(function (section, i) {
      var title = section.querySelector("summary").textContent.toLowerCase();
      var matchSection = q && title.indexOf(q) !== -1;
      var visible = 0;
      section.querySelectorAll("li").forEach(function (li) {
        var show = !q || matchSection || li.textContent.toLowerCase().indexOf(q) !== -1;
        li.classList.toggle("hidden", !show);
        if (show) visible++;
      });
      section.classList.toggle("hidden", visible === 0);
      section.open = q ? visible > 0 : initiallyOpen[i];
      if (visible > 0) any = true;
    });
    if (noResults) noResults.hidden = any;
  };
  if (input) {
    input.addEventListener("input", filter);
    input.addEventListener("keydown", function (e) {
      if (e.key === "Enter") {
        var first = document.querySelector(".sidebar li:not(.hidden) a");
        if (first) window.location.href = first.href;
      } else if (e.key === "Escape") {
        input.value = "";
        filter();
        input.blur();
      }
    });
    document.addEventListener("keydown", function (e) {
      var typing = /INPUT|TEXTAREA|SELECT/.test(document.activeElement && document.activeElement.tagName);
      if (!typing && (e.key === "/" || ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === "k"))) {
        e.preventDefault();
        if (window.innerWidth <= 960) setNav(true);
        input.focus();
      }
    });
  }

  // Keep the current page visible in the sidebar.
  var active = document.querySelector(".sidebar a.active");
  if (active && active.scrollIntoView) active.scrollIntoView({ block: "center" });

  // Highlight the section being read in "On this page".
  var tocLinks = Array.prototype.slice.call(document.querySelectorAll(".toc a"));
  if (tocLinks.length && "IntersectionObserver" in window) {
    var byId = {};
    tocLinks.forEach(function (a) { byId[a.getAttribute("href").slice(1)] = a; });
    var headings = Array.prototype.slice.call(document.querySelectorAll(".doc h2[id], .doc h3[id]"));
    var visible = {};
    var update = function () {
      var current = null;
      for (var i = 0; i < headings.length; i++) {
        if (visible[headings[i].id]) { current = headings[i].id; break; }
      }
      if (!current) {
        for (var j = headings.length - 1; j >= 0; j--) {
          if (headings[j].getBoundingClientRect().top < 120) { current = headings[j].id; break; }
        }
      }
      tocLinks.forEach(function (a) { a.classList.toggle("active", a.getAttribute("href") === "#" + current); });
    };
    var obs = new IntersectionObserver(function (entries) {
      entries.forEach(function (e) { visible[e.target.id] = e.isIntersecting; });
      update();
    }, { rootMargin: "-72px 0px -65% 0px" });
    headings.forEach(function (h) { obs.observe(h); });
  }
})();
