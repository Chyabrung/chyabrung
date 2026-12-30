{% extends "layouts.main" %}
{% import "components.ui" as ui %}
{% block title %}Todos{% endblock %}
{% block content %}
    <h1>Todos</h1>
    <form id="new" method="post" action="/{{ room }}/todos" data-update="#todos">
        {{ csrf_field() }}
        {{ ui.field("title", "Title") }}
        {{ ui.button("Add") }}
    </form>
    {{ ui.button("In a dialog", open="#dialog") }}
    {% call ui.modal("dialog", "New todo") %}
        <form method="post" action="/{{ room }}/todos" data-update="#todos">
            {{ csrf_field() }}
            <input name="title" aria-label="Dialog title" value="{{ old("title") }}">
            <p id="dialog-error">{{ error("title") }}</p>
            <button>Save</button>
        </form>
    {% endcall %}
    {{ ui.search("#todos", value=q) }}
    <div id="todos">
        <ul id="rows" data-live="/{{ room }}/live">{% for todo in todos %}<li>{{ todo }}</li>{% endfor %}</ul>
        <output id="counted"></output>
        <script lang="rust">find("#counted").set_text(format!("{} rows", find_all("#rows li").len()));</script>
    </div>
{% endblock %}
