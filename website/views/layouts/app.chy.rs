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
  {% include "partials.brand" %}
  {% include "partials.links" %}
</header>
<main class="home">{% block content %}{% endblock %}</main>
<footer class="footer">
  <p>Named after the <em>chyabrung</em> (च्याब्रुङ), the traditional drum of the Limbu people of Nepal.</p>
  <nav aria-label="More">
    <a href="/docs/getting-started/">Documentation</a>
    <a href="https://docs.rs/chyabrung" rel="noopener">API reference</a>
    <a href="https://crates.io/crates/chyabrung" rel="noopener">crates.io</a>
    <a href="https://github.com/Chyabrung/chyabrung" rel="noopener">GitHub</a>
  </nav>
</footer>
{% include "partials.copy" %}
</body>
</html>
