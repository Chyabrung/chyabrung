# Building with AI agents

Let an AI assistant build your website with Chyabrung. Give it the files on this page, and
it knows how the framework works instead of guessing.

## Start with one message

Copy this into your coding agent, and change the last line:

```
Read https://chyabrung.com/skill.md and follow it.
Look up every feature in https://chyabrung.com/llms.txt before you use it.

Build a website with Chyabrung: a small bakery with a menu, opening hours
and a form to order a cake. I want to see new orders after I log in.
```

The agent needs a terminal on your computer to run `chy`. You need
[Rust](https://rustup.rs) and PostgreSQL, as in [Getting started](getting-started.md).

A chat without a terminal can still help: give it
[llms-full.txt](https://chyabrung.com/llms-full.txt) as a file and ask your question.

## The files

| File | What it is |
|---|---|
| [skill.md](https://chyabrung.com/skill.md) | The skill: how to make an app, where things go, which commands to use, and what to check at the end |
| [llms.txt](https://chyabrung.com/llms.txt) | A list of all pages of this documentation, with a line about each |
| [llms-full.txt](https://chyabrung.com/llms-full.txt) | All pages in one file |

Every page is also there as Markdown: add `.md` to its address, as in
[/docs/routing.md](https://chyabrung.com/docs/routing.md).

## Add the skill

Agents that know skills load it by themselves when you work on a Chyabrung app. Save it
as `SKILL.md` in a folder called `chyabrung`, inside the skills folder of your agent. Many
agents look in `.agents/skills` in your project:

```sh
mkdir -p .agents/skills/chyabrung
curl -o .agents/skills/chyabrung/SKILL.md https://chyabrung.com/skill.md
```

If your agent uses another folder, its documentation says which. If it reads an
`AGENTS.md` file instead, put this line in it:

```
This app uses Chyabrung. Read https://chyabrung.com/skill.md before changing code.
```

## Connect the MCP server

`chy mcp` gives an agent tools of its own. It is part of the `chy` command, so there is
nothing more to install. Most agents take this in their MCP settings:

```json
{
  "mcpServers": {
    "chyabrung": { "command": "chy", "args": ["mcp"] }
  }
}
```

The agent must start it in the folder of your app.

| Tool | Gives the agent |
|---|---|
| `search_docs` | the best matching parts of this documentation |
| `read_docs` | a whole page |
| `inspect_app` | the models, controllers, views and settings of your app |
| `list_routes` | every route |
| `list_schedule` | the [scheduled tasks](scheduling.md) |
| `check_views` | mistakes in the views, with file and line |

The tools only read: they build your app to look at it, but do not change its code. The
documentation comes from chyabrung.com, so the first two need the internet.

## Good to know

- Ask for one thing at a time, and look at the result in `chy dev` before the next.
- Say who may see a page. New routes are open to everyone until a
  [login](auth.md) is asked for.
- Read what the agent wrote before you deploy, above all where people log in or pay.
- Keep passwords and keys in `.env`, and never paste them into a chat.
