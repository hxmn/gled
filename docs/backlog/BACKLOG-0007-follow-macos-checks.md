# BACKLOG-0007: Confirm two `gled follow` fixes on macOS

- Found in: PLAN-0022, PLAN-0023

- A terminal whose stdin is a `/dev/tty` descriptor gets the TUI. Checked on Linux only.
- The cause of the stuck job-log tab, found with the debug pane (`d`).
