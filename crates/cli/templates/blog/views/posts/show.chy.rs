{% extends "layouts.app" %}

{% block title %}{{ post.title }}{% endblock %}

{% block content %}
    <article>
        <h1 class="text-4xl font-extrabold">{{ post.title }}</h1>
        <p class="mt-2 text-sm text-stone-500">{{ post.created_at|date }}</p>
        <div class="mt-8 whitespace-pre-line leading-relaxed">{{ post.body }}</div>
    </article>
{% endblock %}
