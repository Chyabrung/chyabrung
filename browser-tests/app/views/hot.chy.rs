<!doctype html>
<html lang="en">
<head><meta charset="utf-8"><title>Hot</title></head>
<body>
    <h1 id="version">Version {{ version }}</h1>
    <input id="typed" aria-label="Typed">
    {{ react("Counter", total=version) }}
    <button type="button" data-open="#dialog">Open</button>
    <dialog id="dialog"><p>In the dialog {{ version }}</p></dialog>
    {% if version > 2 %}<script>window.newScript = true</script>{% endif %}
</body>
</html>
