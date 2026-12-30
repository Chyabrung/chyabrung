{% extends "layouts.app" %}

{% block title %}Chyabrung · The fullstack web framework for Rust{% endblock %}
{% block seo %}{{ seo(title="Chyabrung · The fullstack web framework for Rust", description="Routing, database, login, HTML views and background jobs in one Rust framework.", image="/assets/share.jpg", canonical="/") }}{% endblock %}

{% block content %}
<section class="hero">
  <div class="hero-text">
    <h1>Build with rhythm.</h1>
    <p class="lead">Chyabrung is a fullstack web framework for Rust. Routing, database, login, HTML views and background jobs come in one package and are made to work together.</p>
    <p class="actions"><a class="start" href="/docs/getting-started/">Get started</a><a class="more" href="/docs/features/">See all features</a></p>
    {% filter code("sh") %}
cargo install chyabrung-cli
chy new my-app
{% endfilter %}
  </div>
  <div class="stage">{% include "partials.drum" %}</div>
</section>

<section class="tour">
  <h2>From the database to the browser</h2>
  <div class="step">
    <div>
      <h3>Read your data</h3>
      <p>A model is a struct. Write a handler that asks it for rows and gives them to a view.</p>
      <p><a href="/docs/database/">Database and models</a></p>
    </div>
    {% filter code("rust") %}
async fn index() -> Result<View> {
    let posts = Post::query().latest().get().await?;
    Ok(view("posts.index", data! { posts }))
}
{% endfilter %}
  </div>
  <div class="step">
    <div>
      <h3>Show it as HTML</h3>
      <p>Views are HTML files. While you work, a change shows in the browser at once.</p>
      <p><a href="/docs/views/">Views</a></p>
    </div>
    {% filter code("html") %}{% raw %}
{% for post in posts %}
    <a href="/posts/{{ post.id }}">{{ post.title }}</a>
{% endfor %}
{% endraw %}{% endfilter %}
  </div>
  <div class="step">
    <div>
      <h3>Make it move</h3>
      <p>A Rust script in the view runs in the browser. This website is made this way too.</p>
      <p><a href="/docs/interactive/">Interactive pages</a></p>
    </div>
    {% filter code("html") %}
<button id="plus">+</button> <span id="count">0</span>

{{ "<"|safe }}script lang="rust">
    let mut count = 0;
    find("#plus").on_click(move || {
        count += 1;
        find("#count").set_text(count);
    });
</script>
{% endfilter %}
  </div>
  <div class="step">
    <div>
      <h3>Save without a reload</h3>
      <p>On a live page, a button calls a Rust function on the server, and only what changed is updated.</p>
      <p><a href="/docs/live/">Live pages</a></p>
    </div>
    {% filter code("html") %}{% raw %}
<form chy:submit="add">
    <input chy:model="title">
    <button>Add</button>
    <p>{{ error("title") }}</p>
</form>
{% endraw %}{% endfilter %}
  </div>
  <div class="step">
    <div>
      <h3>Add React where you want it</h3>
      <p>Charts, editors and other npm packages go into any page with one line.</p>
      <p><a href="/docs/react/">React components</a></p>
    </div>
    {% filter code("html") %}{% raw %}
<h1>Sales</h1>
{{ react("Chart", sales=sales) }}
{% endraw %}{% endfilter %}
  </div>
</section>
{% endblock %}
