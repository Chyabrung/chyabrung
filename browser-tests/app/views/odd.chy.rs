{% extends "layouts.main" %}
{% block content %}
    <h1>Odd</h1>
    <form method="post" action="/{{ room }}/todos" data-update="#todos">
        {{ csrf_field() }}
        <input name="title"><input name="id"><input name="reset"><button>Save</button>
    </form>
    <ul id="todos"></ul>
{% endblock %}
