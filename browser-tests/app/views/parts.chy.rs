{% extends "layouts.main" %}
{% from "components.ui" import tabs %}
{% block content %}
    {{ tabs([["#first", "First"], ["#second", "Second"], ["#third", "Third"]]) }}
    <section id="first">First text</section><section id="second" hidden>Second text</section><section id="third" hidden>Third text</section>
    {{ image("/assets/picture.png", alt="A picture", width=300) }}
    <div style="height: 2500px"></div>
    <div data-load="/{{ room }}/part">Loading</div>
{% endblock %}
