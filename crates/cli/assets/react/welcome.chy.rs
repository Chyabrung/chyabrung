<!doctype html>
<html lang="{{ locale }}">
<head>
    <meta charset="utf-8">
    <meta name="viewport" content="width=device-width, initial-scale=1">
    <meta name="color-scheme" content="light dark">
    <title>{{ app }} · Chyabrung</title>
    <link rel="icon" href="/assets/favicon.svg" type="image/svg+xml">
    <style>body { margin: 0; }</style>
</head>
<body>
    {% call react("Welcome", app=app, version=version, env=env) %}<noscript>{{ app }} is running</noscript>{% endcall %}
</body>
</html>
