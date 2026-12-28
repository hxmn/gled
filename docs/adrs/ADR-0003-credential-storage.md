# ADR-0003: Credential storage

- Status: Accepted
- Date: 2026-10-21
- Deciders: hxmn

## Context

The requirement is that `gled init` persists credentials into the workspace SQLite database. Users
on desktops may prefer the OS keyring. Users with many workspaces on the same host may prefer one
shared token file. Headless boxes, containers and CI usually have no keyring daemon.

## Decision

`gled init` asks which backend to use. The default is **db**. The `--store <backend>` flag sets it
non-interactively.

| Backend | Where the token lives | Notes |
|---------|-----------------------|-------|
| `db` (default) | `credentials` table in `.gled/gled.db` (file mode 0600) | Matches the requirement and works everywhere |
| `keyring` | OS keyring (Secret Service / macOS Keychain) via the `keyring` crate family; service `gled`, account `<host>` | Unavailable on headless Linux; init detects that and offers another backend |
| `hosts-file` | `$XDG_CONFIG_HOME/gled/hosts.toml` (default `~/.config/gled/hosts.toml`, mode 0600), keyed by host | One token per host, shared by all workspaces |

**Resolution order at runtime** (first hit wins):

1. `GLED_TOKEN` env var
2. `GITLAB_TOKEN` env var (shared with glab)
3. the current workspace's configured backend
4. ancestor workspaces (ADR-0002): a child workspace created by recursive init stores
   `backend = inherit`, so rotating the token at the root rotates it everywhere
5. otherwise, an error that suggests `gled auth login`

**Other rules:**

- **Token metadata.** Scopes, expiry, the token's user and the last-verified time are stored in the
  DB whatever the backend. The data comes from `GET /personal_access_tokens/self`. gled warns when
  the token expires in fewer than 14 days. With `read_api` scope only, gled refuses write commands
  with a clear message.
- **Auth commands.** `gled auth status`, `gled auth login` (rotate or replace the token) and
  `gled auth logout` (remove it).
- **glab import.** If `~/.config/glab-cli/config.yml` has a token for the chosen host, init offers
  to reuse it. gled never writes to glab's config.
- **Redaction.** Tokens never appear in logs, errors, `--json` output or backups.

## Consequences

- Three backends to implement and test. They sit behind one `CredentialStore` trait.
- With the `db` backend, the token sits in plaintext in a 0600 file. `.gled/.gitignore` keeps it out
  of git by accident.

## Alternatives considered

- Keyring only. Rejected: it fails on headless systems.
- hosts-file only. Rejected: it contradicts the requirement that the workspace be self-contained.
