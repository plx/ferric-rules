# 08 — Modules and focus stacks

Companion code for [`docs/users-guide.md` §9](../../../docs/users-guide.md#9-modules-and-focus-stacks).

Run from this directory:

```sh
just check-example
```

What it shows:

- Two modules (`SENSORS`, `ALERTS`) export and import a shared `reading`
  template, then each define a rule that matches it.
- The host pre-asserts one `(reading ...)` fact and uses
  `push_focus` to put ALERTS on the bottom of the stack and SENSORS on
  top. Run drains SENSORS first, then continues with ALERTS.
- Both modules see the same fact, because `ALERTS` imports the template from
  `SENSORS`, but only rules of the focused module fire.

> **Note:** a later module also sees the facts that an earlier one asserts or
> modifies while it has the focus, so phases can be chained this way.
