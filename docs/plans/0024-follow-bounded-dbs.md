# Plan 0024: `gled follow` runs out of file descriptors in large workspaces

- Status: Done (0.20.1, 2026-12-05)
- Milestone: ad hoc (bug fix)
- Target version: 0.20.1
- Related ADRs: ADR-0016 (follow), plan 0015, plan 0023

## Goal

With 0.20.0 the owner saw, on macOS in a group workspace, a job log failing with "failed to
lookup address information: nodename nor servname provided" and then `o` failing with
"cannot run open: Too many open files (os error 24)". After the fix, `follow` keeps a bounded
number of descriptors whatever the number of projects.

## Cause

`Engine::new` opened the workspace DB of every initialized project and kept it for the whole
session. In WAL mode each one holds 3 descriptors (database, `-wal`, `-shm`; measured on Linux:
+48 for 16 open DBs). macOS allows 256 per process by default, so about 80 initialized projects
exhaust it. New sockets then fail: macOS reports that from `getaddrinfo` as "nodename nor
servname provided", which hid the cause. Spawning `open` fails too. Linux usually allows 1024,
which is why the tests never hit it.

## Key decisions

None that need the owner: an internal change with no format or behaviour change.

- `Dbs` opens DBs on demand (through `spawn_blocking`) and keeps at most 16 open, closing the
  least recently used. A task still using an evicted DB keeps its handle until it finishes.
- The startup "involves me" index opens one store at a time and closes it.
- Not done: raising `RLIMIT_NOFILE`. It would need a direct `libc`/`rustix` dependency and only
  hides growth. Revisit if other descriptor pressure shows up.

## Tests

- Unit: 40 project workspaces. Nothing stays open after `Engine::new`, at most 16 DBs are open
  while each project is used, the most recently used is reused, and a project without a workspace
  gets none.

## Acceptance criteria

- [x] The number of open DBs is bounded (16) whatever the number of projects.
- [x] `scripts/check.sh` passes.
- [ ] The owner confirms on macOS (`lsof -p $(pgrep -x gled) | wc -l` stays well under 256).
