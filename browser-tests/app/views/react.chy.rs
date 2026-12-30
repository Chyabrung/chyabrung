{% extends "layouts.main" %}
{% block content %}
<h1>React</h1>
{{ react("Counter", total=total) }}
{% call react("todos/Add", **{"url": "/" ~ room ~ "/todos", "it's": "<b>\"&"}) %}<p id="waiting">Loading</p>{% endcall %}
<p id="total">{{ total }}</p>
{% endblock %}
