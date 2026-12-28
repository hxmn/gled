# BACKLOG-0001: Parse durations with jiff instead of humantime

- Found in: PLAN-0017

`humantime` is unmaintained (RUSTSEC-2026-0542, ignored in `deny.toml`). gled only uses
`parse_duration` and `format_duration`. jiff accepts a different syntax, so this changes what users
can type and needs its own plan.
