# Example app: a helpdesk

A complete, small app to read and copy from. Customers open tickets, support agents answer
them, and the customer gets an email. It is a JSON API without pages, so you can put any
frontend in front of it.

The code is in
[`examples/helpdesk`](https://github.com/Chyabrung/chyabrung/tree/main/examples/helpdesk).

## Run it

```sh
git clone https://github.com/Chyabrung/chyabrung
cd chyabrung/examples/helpdesk
cp .env.example .env     # fill in DB_USERNAME and DB_PASSWORD
chy key:generate
chy db:migrate
chy db:seed              # one agent, one customer, five tickets
chy dev
```

Open `http://127.0.0.1:2007`. It shows the [API docs](openapi.md), where you can try every
route. The seeder makes these logins, both with the password `helpdesk demo`:

| Email | Is |
|---|---|
| `agent@example.com` | a support agent, who sees every ticket |
| `customer@example.com` | a customer, who sees only their own |

## What it can do

| Route | Who | Does |
|---|---|---|
| `/api/auth/...` | everybody | register, log in, reset a password ([Authentication](auth.md)) |
| `GET /api/tickets?q=&status=&page=` | logged in | tickets, searched and filtered |
| `POST /api/tickets` | confirmed email | opens a ticket |
| `GET /api/tickets/{ticket}` | its customer, agents | a ticket with its replies |
| `POST /api/tickets/{ticket}/comments` | its customer, agents | replies; an answer by an agent is also emailed |
| `POST /api/tickets/{ticket}/assign` | agents | takes the ticket |
| `POST /api/tickets/{ticket}/close` | its customer, agents | closes it |
| `GET /api/stats` | agents | how many are open, answered and closed |

## Where to look

| To see | Open |
|---|---|
| Routes with middleware and limits | `src/routes/api.rs` |
| An enum as a column, relations | `src/models/ticket.rs` |
| Handlers that stay short | `src/controllers/ticket_controller.rs` |
| Who may see what | `src/policies/ticket.rs` |
| What the JSON shows | `src/responses/ticket_resource.rs` |
| Foreign keys | `migrations/` |
| An email with its design | `src/mail/ticket_answered.rs`, `templates/mail/ticket_answered.html` |
| Tests with several users | `tests/tickets.rs` |

Three things are worth a closer look:

- **A ticket of somebody else is a `404`, not a `403`.** With `403`, people could count how
  many tickets there are. See `view` in the [policy](authorization.md).
- **Nobody can register as an agent.** `role` is `guarded` in the model, so a `role` in the
  request is ignored. A test checks it.
- **The list stays fast.** `Ticket::with(&["customer", "agent"])` loads all people with two
  queries, however many tickets there are. `assert_max_queries` in the tests keeps it that way.

## How it was made

Most files come from these commands:

```sh
chy new helpdesk
chy add auth postgres sqlite
chy make:auth
chy make:resource Ticket --fields "subject,body:text,priority,status,user_id:int,agent_id:int?"
chy make:model Comment
chy make:policy Ticket
chy make:mail TicketAnswered
chy make:search tickets -c subject,body
```

What is left is the part that makes it a helpdesk.
