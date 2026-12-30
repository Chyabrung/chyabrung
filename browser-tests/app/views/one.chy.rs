{% extends "layouts.main" %}
{% block title %}One{% endblock %}
{% block active %}one{% endblock %}
{% block content %}
    <h1>One</h1>
    <div style="height: 2000px"></div>
    <a id="down" href="/{{ room }}/page/two">Two from below</a>
    <div style="height: 600px"></div>
    <div id="player" data-keep><input aria-label="Kept"></div>
    <script>window.contentRuns = (window.contentRuns || 0) + 1</script>
{% endblock %}
