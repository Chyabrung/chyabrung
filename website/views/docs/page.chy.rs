{% extends "layouts.docs" %}

{% block title %}{{ doc.title|replace("`", "") }} · Chyabrung{% endblock %}
{% block seo %}{{ seo(title=doc.title|replace("`", ""), description=doc.summary, image="/assets/share.jpg", canonical="/docs/" ~ slug ~ "/") }}{% endblock %}

{% block content %}
<article class="doc">
  <h1>{{ doc.title|replace("`", "") }}</h1>
  {{ doc.html|safe }}
  <nav class="pager" aria-label="More pages">
    {% if previous %}<a class="prev" href="/docs/{{ previous.slug }}/"><span>Previous</span>{{ previous.title }}</a>{% endif %}
    {% if next %}<a class="next" href="/docs/{{ next.slug }}/"><span>Next</span>{{ next.title }}</a>{% endif %}
  </nav>
  <p class="edit"><a href="https://github.com/Chyabrung/chyabrung/edit/main/docs/{{ slug }}.md" rel="noopener">Edit this page</a> · <a href="/docs/{{ slug }}.md" data-reload>View as Markdown</a></p>
</article>
{% if doc.toc|length > 1 %}
<aside class="toc">
  <p class="toc-title">On this page</p>
  <ul>
    {% for item in doc.toc %}<li class="l{{ item[0] }}"><a href="#{{ item[1] }}">{{ item[2] }}</a></li>
    {% endfor %}
  </ul>
</aside>
{% endif %}
<script lang="rust">
    use wasm_bindgen::prelude::*;

    #[wasm_bindgen]
    extern "C" {
        type Place;
        #[wasm_bindgen(method, getter, js_name = offsetTop)]
        fn top(this: &Place) -> i32;
    }

    let links = find_all(".toc a");
    if links.is_empty() {
        return Ok(());
    }
    every(150.milliseconds(), move || {
        let scrolled = find("html").raw().map_or(0, |page| page.scroll_top()) + 140;
        let passed = find_all(".doc h2[id], .doc h3[id]")
            .iter()
            .filter(|h| h.raw().is_some_and(|h| h.unchecked_ref::<Place>().top() <= scrolled))
            .count();
        for (i, link) in links.iter().enumerate() {
            if i + 1 == passed { link.add_class("active") } else { link.remove_class("active") }
        }
    });
</script>
{% endblock %}
