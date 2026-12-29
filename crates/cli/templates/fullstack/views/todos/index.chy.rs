{% extends "layouts.app" %}

{% block title %}Todos{% endblock %}

{% block content %}
    <h1 class="mb-6 text-3xl font-bold">Todos <span class="text-stone-400">({{ todos|length }})</span></h1>

    {% if session("status") %}
        <p class="mb-4 rounded bg-green-100 px-4 py-2 text-green-800">{{ session("status") }}</p>
    {% endif %}

    <form method="post" action="/todos" class="mb-2 flex gap-2">
        {{ csrf_field() }}
        <input name="title" value="{{ old("title") }}" placeholder="What needs doing?" class="flex-1 rounded border border-stone-300 px-3 py-2">
        <button class="rounded bg-stone-800 px-4 py-2 text-white">Add</button>
    </form>
    <p class="mb-6 text-sm text-red-700">{{ error("title") }}</p>

    <input id="search" placeholder="Search…" class="mb-4 w-full rounded border border-stone-300 px-3 py-2">

    <ul id="todos" class="divide-y divide-stone-200 rounded border border-stone-200 bg-white">
        {% for todo in todos %}
            <li class="px-4 py-3">
                <input type="checkbox" data-todo="{{ todo.id }}" {% if todo.done %}checked{% endif %} class="mr-3 h-4 w-4">
                <a href="/todos/{{ todo.id }}" class="hover:underline">{{ todo.title }}</a>
            </li>
        {% else %}
            <li class="px-4 py-3 text-stone-500">Nothing to do.</li>
        {% endfor %}
    </ul>

    <script lang="rust">
        find("#search").on_input(|text| {
            for item in find_all("#todos li") {
                if item.text().to_lowercase().contains(&text.to_lowercase()) {
                    item.show();
                } else {
                    item.hide();
                }
            }
        });

        for checkbox in find_all("[data-todo]") {
            let todo = checkbox.clone();
            checkbox.on_change(move |_| {
                let url = format!("/api/todos/{}", todo.attr("data-todo"));
                let done = todo.checked();
                spawn(async move { put::<()>(&url, &json!({ "done": done })).await });
            });
        }
    </script>
{% endblock %}
