{% from "components.ui" import theme_toggle %}
<!doctype html>
<html lang="{{ locale }}" data-theme="{{ theme }}" data-transition>
<head>
    <meta charset="utf-8">
    <meta name="viewport" content="width=device-width, initial-scale=1">
    <title>{% block title %}Home{% endblock %} · {{app_name}}</title>
    <link rel="icon" href="/assets/favicon.svg" type="image/svg+xml">
    <link rel="stylesheet" href="/assets/app.css">
</head>
<body class="min-h-screen bg-stone-50 text-stone-900 dark:bg-stone-950 dark:text-stone-100">
    <header class="border-b border-stone-200 bg-white dark:border-stone-800 dark:bg-stone-900">
        <nav class="mx-auto flex max-w-3xl items-center gap-6 px-6 py-4">
            <a href="/" class="flex items-center gap-2 text-lg font-bold"><img src="/assets/favicon.svg" alt="" width="28" height="28">{{app_name}}</a>
            <span class="ml-auto">{{ theme_toggle() }}</span>
        </nav>
    </header>
    <main class="mx-auto max-w-3xl px-6 py-10">
        {% block content %}{% endblock %}
    </main>
</body>
</html>
