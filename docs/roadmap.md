# Roadmap to 1.0

Chyabrung is at 0.4. You can build real apps with it today, but until 1.0 a name
may still change. Version 1.0 is the promise that this stops: from then on, code that works
keeps working until 2.0 ([Supported versions](support.md)).

## What has to be true for 1.0

1.0 comes out when every line below is done, not on a certain day.

| | Goal | State |
|---|---|---|
| 1 | Two releases in a row in which no working app has to change its code | not started |
| 2 | Every public name has been looked at once more: is it clear, and will we still like it in five years? | started |
| 3 | A check that finds breaking changes runs before every release | done |
| 4 | Every feature is tested on PostgreSQL, MySQL and SQLite | done |
| 5 | Somebody from outside the project has looked at the security of login, sessions, CSRF and uploads | not started |
| 6 | No open bug that loses data, leaks data or stops an app | checked before each release |
| 7 | At least three apps by other people have been live for three months | looking for them |
| 8 | Every public feature has a page here | done |
| 9 | The documentation of an older version stays online next to the newest | not started |

## When

These are goals, not promises. If a line above is not done, the date moves.

| Version | Goal | About |
|---|---|---|
| 0.4.1 | out since January 2027 | A login API in one command, sessions that can be ended, exact types for every column |
| 0.5 | first quarter of 2027 | Names that are not clear enough change (line 2 above) |
| 0.6 | second quarter of 2027 | The last names change. Everything that will be removed is removed here. |
| 0.7 to 0.9 | third quarter of 2027 | No breaking changes. Fixes, speed, and what live apps teach us |
| 1.0 | end of 2027 | The same code as the last 0.x release, with the promise |

## What will not be in 1.0

New large features wait until after 1.0, so that it does not get later and later. A 1.x
release can bring them without breaking your app.

## Can I use it now?

Yes, if you can spend an hour now and then on an upgrade. [Upgrading](upgrading.md) lists
every change, and an app keeps its version until you run `chy upgrade`. For an app that
nobody will touch for years, wait for 1.0.

## Help it along

- **Is your app live?** Tell us in a [GitHub issue](https://github.com/Chyabrung/chyabrung/issues). It counts for line 7.
- **Is a name confusing?** Say so before 0.6. After that it stays.
- **Can you review security?** Read [Report a security problem](support.md#report-a-security-problem).
