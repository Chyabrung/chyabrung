<!doctype html>
<html lang="en">
<head>
    <meta charset="utf-8">
    <meta name="viewport" content="width=device-width, initial-scale=1">
    <title>{% block title %}Home{% endblock %} · {{app_name}}</title>
    <link rel="stylesheet" href="/assets/app.css">
</head>
<body class="min-h-screen bg-white text-stone-900">
    <header class="mx-auto flex max-w-2xl items-center justify-between px-6 py-8">
        <a href="/" class="text-xl font-bold">🥁 {{app_name}}</a>
        <nav class="flex gap-4 text-stone-600">
            <a href="/about">About</a>
            <a href="/posts/new">Write</a>
        </nav>
    </header>
    <main class="mx-auto max-w-2xl px-6 pb-16">
        {% block content %}{% endblock %}
    </main>
</body>
</html>
