{% extends "layouts.app" %}

{% block title %}About{% endblock %}

{% block content %}
    <h1 class="mb-4 text-3xl font-bold">About</h1>
    <p class="mb-6 text-stone-600">The server makes this page. The buttons below run Rust in your browser.</p>

    <div class="flex items-center gap-3">
        <button id="minus" class="rounded bg-stone-200 px-3 py-1">−</button>
        <span id="count" class="w-10 text-center font-mono text-xl">0</span>
        <button id="plus" class="rounded bg-stone-200 px-3 py-1">+</button>
    </div>

    <script lang="rust">
        let count = state(0);

        find("#plus").on_click(move || {
            count.update(|n| *n += 1);
            find("#count").set_text(count.get());
        });

        find("#minus").on_click(move || {
            count.update(|n| *n -= 1);
            find("#count").set_text(count.get());
        });
    </script>
{% endblock %}
