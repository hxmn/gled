# Terms

The words used in the code, the docs and the commit messages. Each thing has one name
(`docs/CONVENTIONS.md`, rule 1). Add a new term here before using it.

## Workspace

| Term | Meaning |
|------|---------|
| workspace | A directory with a `.gled/` folder, for one project, group or instance |
| root | A group or instance workspace: the workspace that contains child project workspaces. Also the top directory of a workspace, in paths |
| chain | A workspace and the workspaces around it, nearest first. Config and credentials are inherited along it |
| instance | A GitLab server |
| store | The SQLite database of a workspace, `.gled/gled.db` |
| mirror | The copy of GitLab's data in the store (module `store::mirror`) |
| raw | An object exactly as the API returned it, kept as JSON |
| blob | A downloaded artifact archive or package file |
| oplog | The log of operations gled carried out on the server |

## Documents and sync

| Term | Meaning |
|------|---------|
| document, `doc` | An MR or issue as an editable markdown file (module `doc`) |
| entry | One label or milestone in a list file, or one file in the change list |
| marker | An HTML comment in a document that delimits threads and notes |
| scaffold | A new file made by `gled mr new` or `gled issue new`, not on the server yet |
| pull | Fetching from GitLab into the store, and then into files |
| push | Sending local edits to GitLab |
| base, local, remote | The three sides of a merge: last synced, edited in the file, on the server |
| resource group | A part of a pull that can fail on its own: MRs, issues, CI, … |
| watermark | The newest server `updated_at` a resource group has seen. The next pull starts there |
| materialize | Write the files that belong to the store's contents |
| operation, `op` | One change `push` makes on the server |

## GitLab

| Term | Meaning |
|------|---------|
| MR | Merge request |
| `id`, `iid` | The instance-wide number of an object, and its number within the project |
| project id | The `id` of a project. Never abbreviated in names |
| noteable | Something that has discussions: an MR or an issue |
| item | An MR or an issue, where either is meant |
| discussion, thread | GitLab's API object, and its form in a document |
| note | One comment in a discussion |
| ref | A branch or tag name |
| trace | The raw log of a job, as GitLab stores it |
| section | A foldable part of a job log |
| resource | A kind of thing `gled list` can list |
| candidate | An artifact or package that `gled remove` would delete |

## `gled follow`

| Term | Meaning |
|------|---------|
| event | One row of the stream |
| feed | GitLab's activity events, one of the sources of the stream |
| stream | The list of events on screen |
| label | The two letters that open a row's job log. In every other context, a GitLab label |
| watcher | The task that follows one job's log |

## Generic words

`docs/CONVENTIONS.md` rule 4 allows these only as defined here.

| Term | Meaning |
|------|---------|
| info | The neutral state of an event, and the log level |
| metadata | The answer of GitLab's `/metadata` endpoint |

## Abbreviations

These are established and fine in any name: `api`, `args`, `ascii`, `ci`, `cli`, `csv`, `db`, `dir`,
`doc`, `env`, `id`, `iid`, `io`, `json`, `max`, `min`, `mr`, `op`, `sha`, `sql`, `tls`, `toml`,
`tty`, `tui`, `ui`, `url`, `utf8`, `yaml`, and `cx` for a context. So are the names that Rust or a
trait we implement chose, such as `str`, `len`, `from_str` and `verify_server_cert`.
