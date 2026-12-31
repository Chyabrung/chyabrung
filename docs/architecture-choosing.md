# Choosing an architecture

An architecture says how a whole app is divided. A [pattern](architecture-patterns.md) says
how to write one part of it. You need little of both to start, and you can change later.

**Not sure? Start with what `chy new` gives you.** It is enough for most apps.

## Which one?

| Your app | Choose | Start with |
|---|---|---|
| is new, or small | folders by type | `chy make:resource Post` |
| has many subjects, or several people work on it | [modules](architecture-modules.md) | `chy make:module Orders` |
| has parts with their own team, servers or release day | [microservices](services.md) | `chy make:messages` |
| is only the backend of a mobile app or another frontend | an API | routes in `src/routes/api.rs` |
| serves many customers, each with their own address | [multi-tenancy](tenancy.md) | `tenancy(..)` |
| is a site that rarely changes | a static site | `chy build --static` |

## Folders by type

All models in one folder, all controllers in another:

```text
src/
  controllers/   order_controller.rs, user_controller.rs
  models/        order.rs, user.rs
  services/      payment_service.rs
```

This is the classic model, view, controller (MVC) way. It is easy to learn, because every kind
of file has one place. With 50 models, one change takes you through many folders.

## Modules

Everything about one subject in one folder:

```text
src/modules/
  orders/        controller.rs, model.rs, service.rs ...
  users/         controller.rs, model.rs, service.rs ...
```

It is still one app, started and deployed as one. See [Modules](architecture-modules.md).

You can mix them: keep small things in the folders by type, and make a module for a subject that
grows.

## Layers

Each layer only talks to the one below it:

```text
 controller     what comes in, what goes out
     |
  service       the rules of your business
     |
 repository     the queries
     |
  database
```

Layers fit in both kinds of folders. More layers make big apps easier to change, and small apps
harder to read, so add one when you need it. See
[Service](architecture-patterns.md#service) and [Repository](architecture-patterns.md#repository).

## Events

One part says what happened, and others react, without knowing each other:

| Who reacts | Use |
|---|---|
| the same app, when a model is saved | [model hooks](models.md) |
| the same app, later | [jobs](jobs.md) |
| open browsers | [live updates](interactive.md) |
| other apps | [`service::emit`](services.md) |

## Microservices

Several apps that send each other messages. Every one can be deployed by itself, but there is
more to run, and a message can get lost or come twice. Move to them when you have a reason, not
as a start. [Modules](architecture-modules.md#from-module-to-service) make that step small. See
[Microservices](services.md).

## What does not fit?

A Chyabrung app is a program that keeps running. It is not made of separate functions that a
cloud starts for each request. The nearest is [Cloudflare](deployment.md#cloudflare), where the
whole app sleeps while nobody visits.
