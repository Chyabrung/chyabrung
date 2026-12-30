{% extends "layouts.app" %}

{% block title %}{{ message }}{% endblock %}

{% block content %}
    <div class="py-16 text-center">
        <h1 class="text-5xl font-bold">{{ status }}</h1>
        <p class="mt-4 text-stone-600 dark:text-stone-300">{{ message }}</p>
    </div>
{% endblock %}
