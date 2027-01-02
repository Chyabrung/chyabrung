{% set button_base = "inline-flex items-center justify-center rounded-lg px-4 py-2 text-sm font-medium transition focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-blue-600 disabled:opacity-50" %}
{% set button_looks = {
    "primary": "bg-stone-900 text-white hover:bg-stone-700 dark:bg-white dark:text-stone-900 dark:hover:bg-stone-200",
    "secondary": "border border-stone-300 bg-white text-stone-900 hover:bg-stone-100 dark:border-stone-700 dark:bg-stone-900 dark:text-stone-100 dark:hover:bg-stone-800",
    "danger": "bg-red-600 text-white hover:bg-red-700",
    "ghost": "text-stone-600 hover:bg-stone-100 dark:text-stone-300 dark:hover:bg-stone-800"
} %}
{% set input_look = "w-full rounded-lg border border-stone-300 bg-white px-3 py-2 text-sm text-stone-900 placeholder:text-stone-400 focus:border-blue-600 focus:outline-2 focus:outline-blue-600/30 aria-invalid:border-red-600 dark:border-stone-700 dark:bg-stone-900 dark:text-stone-100" %}

{% macro button(label, look="primary", type="submit", open="", class="") %}
    <button type="{{ "button" if open else type }}" {% if open %}data-open="{{ open }}"{% endif %} class="{{ button_base }} {{ button_looks[look] }} {{ class }}">{{ label }}</button>
{% endmacro %}

{% macro link_button(label, href, look="primary", class="") %}
    <a href="{{ href }}" class="{{ button_base }} {{ button_looks[look] }} {{ class }}">{{ label }}</a>
{% endmacro %}

{% macro field(name, label, type="text", value="", placeholder="") %}
    <div class="space-y-1">
        <label for="{{ name }}" class="block text-sm font-medium">{{ label }}</label>
        <input id="{{ name }}" name="{{ name }}" type="{{ type }}" {% if type != "password" %}value="{{ old(name, value) }}"{% endif %} placeholder="{{ placeholder }}" {% if error(name) %}aria-invalid="true" aria-describedby="{{ name }}-error"{% endif %} class="{{ input_look }}">
        {% if error(name) %}<p id="{{ name }}-error" class="text-sm text-red-700 dark:text-red-400">{{ error(name) }}</p>{% endif %}
    </div>
{% endmacro %}

{% macro textarea(name, label, value="", rows=6, placeholder="") %}
    <div class="space-y-1">
        <label for="{{ name }}" class="block text-sm font-medium">{{ label }}</label>
        <textarea id="{{ name }}" name="{{ name }}" rows="{{ rows }}" placeholder="{{ placeholder }}" {% if error(name) %}aria-invalid="true" aria-describedby="{{ name }}-error"{% endif %} class="{{ input_look }}">{{ old(name, value) }}</textarea>
        {% if error(name) %}<p id="{{ name }}-error" class="text-sm text-red-700 dark:text-red-400">{{ error(name) }}</p>{% endif %}
    </div>
{% endmacro %}

{% macro select(name, label, options, value="") %}
    <div class="space-y-1">
        <label for="{{ name }}" class="block text-sm font-medium">{{ label }}</label>
        <select id="{{ name }}" name="{{ name }}" {% if error(name) %}aria-invalid="true" aria-describedby="{{ name }}-error"{% endif %} class="{{ input_look }}">
            {% for option in options %}<option value="{{ option[0] }}" {% if old(name, value)|string == option[0]|string %}selected{% endif %}>{{ option[1] }}</option>{% endfor %}
        </select>
        {% if error(name) %}<p id="{{ name }}-error" class="text-sm text-red-700 dark:text-red-400">{{ error(name) }}</p>{% endif %}
    </div>
{% endmacro %}

{% macro search(target, name="q", value="", placeholder="Search…") %}
    <input type="search" name="{{ name }}" value="{{ value }}" placeholder="{{ placeholder }}" aria-label="{{ placeholder }}" autocomplete="off" data-search="{{ target }}" class="{{ input_look }}">
{% endmacro %}

{% macro card(title="") %}
    <section class="rounded-xl border border-stone-200 bg-white p-6 shadow-sm dark:border-stone-800 dark:bg-stone-900">
        {% if title %}<h2 class="mb-4 text-lg font-semibold">{{ title }}</h2>{% endif %}
        {{ caller() }}
    </section>
{% endmacro %}

{% macro badge(label, color="gray") %}
    {% set colors = {
        "gray": "bg-stone-100 text-stone-700 dark:bg-stone-800 dark:text-stone-300",
        "green": "bg-green-100 text-green-800 dark:bg-green-950 dark:text-green-300",
        "red": "bg-red-100 text-red-800 dark:bg-red-950 dark:text-red-300",
        "blue": "bg-blue-100 text-blue-800 dark:bg-blue-950 dark:text-blue-300"
    } %}
    <span class="inline-block rounded-full px-2.5 py-0.5 text-xs font-medium {{ colors[color] }}">{{ label }}</span>
{% endmacro %}

{% macro alert(message, color="blue") %}
    {% set colors = {
        "blue": "border-blue-200 bg-blue-50 text-blue-900 dark:border-blue-900 dark:bg-blue-950 dark:text-blue-200",
        "green": "border-green-200 bg-green-50 text-green-900 dark:border-green-900 dark:bg-green-950 dark:text-green-200",
        "red": "border-red-200 bg-red-50 text-red-900 dark:border-red-900 dark:bg-red-950 dark:text-red-200"
    } %}
    <p role="status" class="rounded-lg border px-4 py-3 text-sm {{ colors[color] }}">{{ message }}</p>
{% endmacro %}

{% macro modal(id, title) %}
    <dialog id="{{ id }}" data-dismiss aria-labelledby="{{ id }}-title" class="m-auto w-full max-w-md rounded-xl bg-white p-6 text-stone-900 shadow-xl backdrop:bg-black/50 dark:bg-stone-900 dark:text-stone-100">
        <div class="mb-4 flex items-center justify-between gap-4">
            <h2 id="{{ id }}-title" class="text-lg font-semibold">{{ title }}</h2>
            <button type="button" data-close aria-label="Close" class="rounded p-1 text-xl leading-none text-stone-500 hover:text-stone-900 dark:hover:text-white">×</button>
        </div>
        {{ caller() }}
    </dialog>
{% endmacro %}

{% macro dropdown(label) %}
    <details data-menu class="relative inline-block">
        <summary class="{{ button_base }} {{ button_looks.secondary }} cursor-pointer list-none [&::-webkit-details-marker]:hidden">{{ label }} <span aria-hidden="true" class="ml-2">▾</span></summary>
        <div class="absolute right-0 z-20 mt-2 grid min-w-48 rounded-lg border border-stone-200 bg-white p-1 shadow-lg dark:border-stone-800 dark:bg-stone-900">
            {{ caller() }}
        </div>
    </details>
{% endmacro %}

{% macro menu_link(label, href) %}
    <a href="{{ href }}" class="rounded px-3 py-2 text-sm hover:bg-stone-100 dark:hover:bg-stone-800">{{ label }}</a>
{% endmacro %}

{% macro tabs(items) %}
    <div data-tabs role="tablist" class="flex gap-4 border-b border-stone-200 dark:border-stone-800">
        {% for item in items %}
            <button type="button" role="tab" data-tab="{{ item[0] }}" aria-controls="{{ item[0]|replace("#", "") }}" aria-selected="{{ "true" if loop.first else "false" }}" class="-mb-px border-b-2 border-transparent px-1 py-2 text-sm font-medium text-stone-500 aria-selected:border-stone-900 aria-selected:text-stone-900 dark:aria-selected:border-white dark:aria-selected:text-white">{{ item[1] }}</button>
        {% endfor %}
    </div>
{% endmacro %}

{% macro table(headings) %}
    <div class="overflow-x-auto rounded-xl border border-stone-200 dark:border-stone-800">
        <table class="w-full text-left text-sm [&_td]:px-4 [&_td]:py-3 [&_tr]:border-t [&_tr]:border-stone-200 dark:[&_tr]:border-stone-800">
            <thead class="bg-stone-50 text-stone-500 dark:bg-stone-900 dark:text-stone-400">
                <tr class="!border-t-0">{% for heading in headings %}<th scope="col" class="px-4 py-3 font-medium">{{ heading }}</th>{% endfor %}</tr>
            </thead>
            {{ caller() }}
        </table>
    </div>
{% endmacro %}

{% macro pagination(page, update="") %}
    {% if page.last_page > 1 %}
        <nav aria-label="Pages" {% if update %}data-update="{{ update }}"{% endif %} class="flex items-center justify-between gap-4 text-sm">
            {% if page.current_page > 1 %}{{ link_button("← Previous", page_url([page.current_page - 1, page.last_page]|min), look="secondary") }}{% else %}<span></span>{% endif %}
            <span class="text-stone-500">Page {{ page.current_page }} of {{ page.last_page }}</span>
            {% if page.current_page < page.last_page %}{{ link_button("Next →", page_url(page.current_page + 1), look="secondary") }}{% else %}<span></span>{% endif %}
        </nav>
    {% endif %}
{% endmacro %}

{% macro load_more(page, target, label="Load more") %}
    {% if page.current_page < page.last_page %}
        <a href="{{ page_url(page.current_page + 1) }}" data-append="{{ target }}" data-load class="{{ button_base }} {{ button_looks.secondary }} w-full aria-busy:animate-pulse">{{ label }}</a>
    {% endif %}
{% endmacro %}

{% macro skeleton(lines=3) %}
    <div aria-hidden="true" class="animate-pulse space-y-3">
        {% for _ in range(lines) %}<div class="h-4 rounded bg-stone-200 dark:bg-stone-800 {% if loop.last %}w-2/3{% endif %}"></div>{% endfor %}
    </div>
{% endmacro %}

{% macro theme_toggle() %}
    <button type="button" data-theme-toggle aria-label="Dark mode" class="rounded-lg p-2 text-stone-600 hover:bg-stone-100 dark:text-stone-300 dark:hover:bg-stone-800">
        <span aria-hidden="true" class="dark:hidden">☾</span><span aria-hidden="true" class="hidden dark:inline">☀</span>
    </button>
{% endmacro %}
