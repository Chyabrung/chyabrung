{% extends "layouts.main" %}
{% block title %}Stream{% endblock %}
{% block content %}
    <h1>Stream</h1>
    <div data-later="slow">Loading slow</div>
    <div data-later="quick">Loading quick</div>
    <div data-later="broken" id="broken">Loading broken</div>
{% endblock %}
