{% extends "layouts.app" %}

{% block title %}Home{% endblock %}

{% block content %}
    <h1 class="mb-8 text-4xl font-extrabold">Latest posts</h1>
    <ul class="space-y-6">
        {% for post in posts %}
            <li>
                <a href="/posts/{{ post.slug }}" class="text-2xl font-semibold hover:underline">{{ post.title }}</a>
                <p class="text-sm text-stone-500">{{ post.created_at|date }}</p>
            </li>
        {% else %}
            <li class="text-stone-500">No posts yet. Run `chy db:seed` or write one!</li>
        {% endfor %}
    </ul>
{% endblock %}
