# Supported versions

Which versions of Chyabrung get fixes, and for how long.

| Version | New features | Bug fixes | Security fixes |
|---|---|---|---|
| Newest | yes | yes | yes |
| Major version before it | no | 6 months | 12 months |
| Older | no | no | no |

The months count from the day the next major version comes out. An example: when 2.0 comes
out on 1 March, version 1 gets bug fixes until 1 September, and security fixes until 1 March
of the next year.

Fixes go into the newest release of a major version. If 1.4 is the newest, a fix comes as
1.4.1, not as 1.2.1. Moving from 1.2 to 1.4 does not break your code:

```sh
chy upgrade
```

## Before 1.0

Until 1.0 is out, only the newest version gets fixes. Between 0.4 and 0.5, things may be
removed or renamed. [Upgrading](upgrading.md) lists each change. The
[roadmap](roadmap.md) says what has to be done before 1.0.

## Which version do I have?

```sh
cargo tree -i chyabrung   # in the folder of your app
```

`chy upgrade` takes the newest release of your major version. With a new `chy`
(`chy self-update`), it also tells you when there is a new major version. See [Move to a new major version](upgrading.md#move-to-a-new-major-version).

## Report a security problem

Please do not open a public issue: others could use the problem before there is a fix.
[Report it privately on GitHub](https://github.com/Chyabrung/chyabrung/security/advisories/new)
and say:

- which version you use,
- what somebody could do with it,
- the steps or a small example that show it.

When the fix is released, it is described in the
[security advisories](https://github.com/Chyabrung/chyabrung/security/advisories), with your
name if you like.
