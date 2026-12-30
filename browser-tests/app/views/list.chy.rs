{% extends "layouts.main" %}
{% from "components.ui" import load_more %}
{% block content %}
    <ul id="items">{% for item in items %}<li style="height: 80px">Item {{ item }}</li>{% endfor %}</ul>
    {{ load_more(page, "#items") }}
{% endblock %}
