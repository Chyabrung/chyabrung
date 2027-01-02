{% extends "layouts.main" %}
{% block title %}Board {{ count }}{% endblock %}
{% block content %}
<h1>Board</h1>
<a id="away" href="/{{ room }}/todos">Todos</a>
<button id="add" chy:click="add(2)">Add</button> <b id="count">{{ count }}</b>
<button id="slow" chy:click="slow">Slow</button>
<p id="any" chy:loading>Working</p>
<p id="only-slow" chy:loading="slow">Slowly</p>
<p id="only-add" chy:loading="add">Adding</p>
<button id="fail" chy:click="fail">Fail</button>
<button id="leave" chy:click="leave">Leave</button>
<button id="run-script" chy:click="run_script">Run script</button>

<form chy:submit="save">
    <input id="title" chy:model="title"><span id="title-error">{{ error("title") }}</span>
    <button id="save">Save</button>
</form>
<input id="search" chy:model.live="search">
<label><input type="checkbox" id="done" chy:model="done"> Done</label>
<i id="is-done">{{ "done" if done else "open" }}</i>

<form id="odd"><input name="id"><input name="type"><input name="reset"></form>

<button id="open" data-open="#dialog">Dialog</button>
<dialog id="dialog">
    <form chy:submit="save"><input id="dialog-title" chy:model="title" aria-invalid="{{ has_errors() }}"><button id="dialog-save">Save</button></form>
</dialog>

<ul id="rows">
    {% for todo in todos %}
        <li chy:key="{{ todo }}">{{ todo }} <input class="note"> <button chy:click='remove({{ todo|tojson }})' chy:confirm="Remove {{ todo }}?">x</button></li>
    {% endfor %}
</ul>
{{ react("Counter", total=count) }}
<div id="mine" chy:ignore>server</div>
<div data-tabs><button data-tab="#tab-a" id="a">A</button><button data-tab="#tab-b" id="b">B</button></div>
<p id="tab-a">Tab A</p><p id="tab-b" hidden>Tab B</p>
<p id="polled" chy:poll="1s">{{ total }} in all</p>
<div data-live="/{{ room }}/live"></div>
{% endblock %}
