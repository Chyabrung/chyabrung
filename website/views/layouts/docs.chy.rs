<!doctype html>
<html lang="en" data-transition>
<head>
{% include "partials.head" %}
<title>{% block title %}{% endblock %}</title>
{% block seo %}{% endblock %}
{% include "partials.share" %}
</head>
<body>
<header class="topbar">
  <button class="menu" type="button" aria-label="Pages"><svg viewBox="0 0 24 24" width="20" height="20" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round"><path d="M4 7h16M4 12h16M4 17h16"/></svg></button>
  {% include "partials.brand" %}
  <div class="search"><svg viewBox="0 0 24 24" width="16" height="16" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round"><circle cx="11" cy="11" r="6.5"/><path d="M20 20l-4-4"/></svg><input id="search" type="search" placeholder="Search docs" aria-label="Search documentation" autocomplete="off"><kbd>/</kbd></div>
  {% include "partials.links" %}
</header>
<div class="shell">
  <nav class="sidebar" aria-label="Documentation">
    {% for section in sections %}
    <details class="section"{% if section.open %} open{% endif %}>
      <summary>{{ section.title }}<svg class="chev" viewBox="0 0 20 20" width="14" height="14"><path d="M7 5l6 5-6 5" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round"/></svg></summary>
      <ul>
        {% for page in section.pages %}
        <li><a href="/docs/{{ page.slug }}/"{% if page.slug == slug %} class="active" aria-current="page"{% endif %}>{{ page.title }}</a></li>
        {% endfor %}
      </ul>
    </details>
    {% endfor %}
    <p class="no-results" hidden>No pages match.</p>
  </nav>
  <main class="content">{% block content %}{% endblock %}</main>
</div>
<div class="scrim"></div>
{% include "partials.copy" %}
<script lang="rust">
    use wasm_bindgen::prelude::*;

    #[wasm_bindgen]
    extern "C" {
        type Place;
        #[wasm_bindgen(method, getter, js_name = offsetTop)]
        fn top(this: &Place) -> i32;

        type Keys;
        #[wasm_bindgen(method, getter, js_name = ctrlKey)]
        fn ctrl(this: &Keys) -> bool;
        #[wasm_bindgen(method, getter, js_name = metaKey)]
        fn command(this: &Keys) -> bool;
    }

    let active = find(".sidebar a.active");
    if let (Some(sidebar), Some(link)) = (find(".sidebar").raw(), active.raw()) {
        sidebar.set_scroll_top(link.unchecked_ref::<Place>().top() - sidebar.client_height() / 2);
    }

    fn filter(search: &str) {
        let search = search.trim().to_lowercase();
        let mut any = false;
        for section in find_all(".sidebar .section") {
            let whole = section.find("summary").text().to_lowercase().contains(&search);
            let mut shown = false;
            for item in section.find_all("li") {
                if whole || item.text().to_lowercase().contains(&search) {
                    item.show();
                    shown = true;
                } else {
                    item.hide();
                }
            }
            if shown { section.show() } else { section.hide() }
            let open = if search.is_empty() { section.find("a.active").exists() } else { shown };
            if open { section.set_attr("open", "") } else { section.remove_attr("open") }
            any |= shown;
        }
        if any { find(".no-results").hide() } else { find(".no-results").show() }
    }

    fn close() {
        if !find("#search").value().is_empty() {
            find("#search").set_value("");
            filter("");
        }
        find("body").remove_class("nav-open");
    }

    find(".menu").on_click(|| find("body").toggle_class("nav-open"));
    find(".scrim").on_click(close);
    find(".sidebar").on("click", |event| {
        if event.target().closest("a").exists() {
            close();
        }
    });

    find("#search").on("focus", |_| find("body").add_class("nav-open"));
    find("#search").on_input(|text| filter(&text));
    find("#search").on("keydown", |event| match event.key().as_str() {
        "Enter" => {
            let first = find(".sidebar li:not([hidden]) a");
            if first.exists() && !find("#search").value().is_empty() {
                go(&first.attr("href"));
                close();
            }
        }
        "Escape" => close(),
        _ => {}
    });
    find("body").on("keydown", |event| {
        let keys = event.raw().unchecked_ref::<Keys>();
        let typing = event.target().closest("input, textarea, select").exists();
        let slash = event.key() == "/" && !typing;
        let palette = event.key().eq_ignore_ascii_case("k") && (keys.ctrl() || keys.command());
        if (slash || palette) && find("#search").exists() {
            event.prevent_default();
            find("#search").focus();
        }
    });
</script>
</body>
</html>
