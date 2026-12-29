{% extends "layouts.app" %}

{% block title %}{{ todo.title }}{% endblock %}

{% block content %}
    <a href="/" class="text-sm text-stone-500">← back</a>
    <h1 class="mt-2 text-3xl font-bold">{{ todo.title }}</h1>
    <p class="mt-2">{% if todo.done %}✅ Done{% else %}⏳ Open{% endif %}</p>
{% endblock %}
