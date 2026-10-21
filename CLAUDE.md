@AGENTS.md

## Claude Code specifics

- **Asking about decisions.** Ask about key decisions (Workflow step 3) with `AskUserQuestion`.
  Each option needs a one-line trade-off, and the recommended option goes first, marked
  "(Recommended)". Ask before writing the plan's Design section, not after the code exists.
- **Auto mode.** The owner implements milestones in auto mode at effort `high` (`/effort high`).
  Auto mode does not waive Workflow step 3. If a key decision comes up that no ADR covers, stop and
  ask.
- **Context.** Do broad research (GitLab doc pages, crate APIs) in subagents. Write the conclusions
  into the plan or into `docs/reference/`, so later sessions don't have to repeat it.
- **Milestones.** One milestone per session, if possible. At the end, report the version, what was
  verified (with the commands run), and anything skipped.
