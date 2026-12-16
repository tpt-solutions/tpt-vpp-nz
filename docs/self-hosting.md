# Self-hosting tpt-vpp

tpt-vpp runs on your own machine and keeps its data there. This guide covers
installing, configuring, running, backing up and upgrading it.

Status: pre-alpha. The orchestrator, store, engine and API work. Real hardware
adapters and live price feeds are not yet available, so a fresh install holds
every device until prices are recorded. See [todo.md](../todo.md).

## Requirements

- Linux (x86_64 or arm64, including Raspberry Pi OS 64-bit), Windows, or Docker.
- Nothing else for the binary. SQLite is bundled.

## First run

```sh
tpt-vpp init --config /etc/tpt-vpp/config.toml   # or ./tpt-vpp.toml
```

This writes a starter config with a new random API token. The token is only
stored in the file (owner-only on Linux). Keep the file private: anyone with the
token can read data and stop or change devices.

Settings can also come from environment variables, which override the file:

| Variable | Meaning |
|---|---|
| `TPT_VPP_API_TOKEN` | API bearer token (overrides `api.token`) |
| `TPT_VPP_LISTEN` | Listen address, default `127.0.0.1:8740` |
| `TPT_VPP_SQLITE_PATH` | Database file |
| `TPT_VPP_LOG` | Log filter, for example `info` or `tpt_vpp=debug` |
| `TPT_VPP_LOG_JSON=1` | JSON log lines |

## Running

```sh
tpt-vpp --config /etc/tpt-vpp/config.toml
```

On Linux, install the systemd unit in `deploy/tpt-vpp.service`. With Docker,
use `deploy/docker-compose.yml`, which publishes the API on `127.0.0.1` only.

## Using the API

Every route except `/v1/health` needs the token:

```sh
curl -H "Authorization: Bearer $TOKEN" http://127.0.0.1:8740/v1/devices
curl -H "Authorization: Bearer $TOKEN" http://127.0.0.1:8740/v1/audit/verify
curl -X POST -H "Authorization: Bearer $TOKEN" http://127.0.0.1:8740/v1/emergency-stop
```

Stop all devices at once with `POST /v1/emergency-stop`. Release with
`DELETE /v1/emergency-stop`.

## Using PostgreSQL instead of SQLite

SQLite is the default and needs no setup. To use PostgreSQL, set:

```
TPT_VPP_BACKEND=postgres
TPT_VPP_POSTGRES_URL=postgres://user:password@127.0.0.1:5432/tptvpp?sslmode=disable
```

Limits in this build:

- **No TLS.** The URL must contain `sslmode=disable`, or tpt-vpp refuses to connect. Only use
  this on a trusted network or on the same host. Remote servers that require TLS (including
  Supabase) are not supported yet.
- Backups use `pg_dump` or your provider's tools. `tpt-vpp` does not back up a Postgres database.
- The audit log trigger and advisory lock work the same as with SQLite.

## Backup and restore

Back up the database while the service runs. The backup is consistent:

```sh
# Using the library's backup (called from a maintenance script or the UI later):
# store.backup_to(Path::new("/var/backups/tpt-vpp-2026-12-17.sqlite3"))
```

Until a backup command exists in the binary, stop the service and copy the
database file (`tpt-vpp.sqlite3`, plus any `-wal` and `-shm` files) together.
To restore, stop the service, put the copy back, and start it again. Then check
`GET /v1/audit/verify`: it should report `"intact": true`.

## Upgrading

Migrations run automatically at start-up and are recorded in the
`schema_migrations` table. Take a backup before upgrading. Migrations are
never edited once shipped. Note that the binary does not yet refuse a database
written by a newer version, so do not run an older binary against a database
an upgraded one has already opened. Keep the old binary and its backup until
the new version has run cleanly.

## Privacy

Everything stays on your machine. The orchestrator makes outbound calls only to
the adapters and price sources you configure. Logs contain device IDs and
decisions, not tokens.
