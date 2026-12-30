{% from "components.ui" import dropdown, menu_link, theme_toggle %}
<!doctype html>
<html lang="en" data-theme="{{ theme }}">
<head>
    <meta charset="utf-8">
    <title>{% block title %}Test{% endblock %}</title>
    <link rel="stylesheet" href="/assets/site.css">
    {% block head %}{% endblock %}
</head>
<body>
    <nav id="nav">
        {% for name in ["one", "two"] %}<a href="/{{ room }}/page/{{ name }}">{{ name|title }}</a> {% endfor %}
        <a href="/{{ room }}/todos">Todos</a>
        <a href="/{{ room }}/page/plain">Plain</a>
        <a href="/{{ room }}/stream">Stream</a>
        <a href="/{{ room }}/page/logout">Log out</a>
        <input id="typed" aria-label="In the layout">
        {% call dropdown("Menu") %}{{ menu_link("Second page", "/" ~ room ~ "/page/two") }}{% endcall %}
        {{ theme_toggle() }}
        <span id="ticks">0</span>
        <span id="active">{% block active %}{% endblock %}</span>
    </nav>
    <main>{% block content %}{% endblock %}</main>
    <script>window.layoutRuns = (window.layoutRuns || 0) + 1</script>
    <script lang="rust">
        let ticks = find("#ticks");
        every(50.milliseconds(), move || ticks.set_text(ticks.text().parse::<i32>().unwrap_or(0) + 1));
    </script>
</body>
</html>
