{% extends "layouts.app" %}

{% block title %}Write a post{% endblock %}

{% block content %}
    <h1 class="mb-6 text-3xl font-bold">Write a post</h1>
    <form method="post" action="/posts" class="space-y-4">
        {{ csrf_field() }}
        <input name="title" value="{{ old("title") }}" placeholder="Title" {% if error("title") %}aria-invalid="true"{% endif %} class="w-full rounded border px-3 py-2">
        <p class="text-sm text-red-700">{{ error("title") }}</p>
        <textarea name="body" rows="10" placeholder="Write something…" {% if error("body") %}aria-invalid="true"{% endif %} class="w-full rounded border px-3 py-2">{{ old("body") }}</textarea>
        <p class="text-sm text-red-700">{{ error("body") }}</p>
        <button class="rounded bg-stone-900 px-4 py-2 text-white">Publish</button>
    </form>
{% endblock %}
