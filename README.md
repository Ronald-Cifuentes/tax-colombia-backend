# tax-colombia-backend

`dian-server`, a drop-in replacement for the apidian HTTP API (DIAN electronic invoicing for Colombia), written in
Rust. It issues, signs and sends invoices, notes, payroll and support documents to DIAN, keeps them in MariaDB and on
disk, mails them and calls webhooks.

This repository is the API only. The administration UI has its own repository and server. The DIAN engine crates and
`dian-db`, which owns the database migrations, are crates.io dependencies. Architecture, contracts and the other
repositories are described in [tax-colombia-docs](https://github.com/Ronald-Cifuentes/tax-colombia-docs).

## Run

Docker Compose runs MariaDB and the API at <http://127.0.0.1:8080>. Secrets come from environment variables that a
secret manager injects:

```sh
infisical run -- docker compose up
```

| Variable | Meaning |
|---|---|
| `DB_PASSWORD` | Password of the `user_api` MariaDB account |
| `DB_ROOT_PASSWORD` | Password of the MariaDB `root` account |
| `DATABASE_URL` | `mysql://user_api:<DB_PASSWORD>@mariadb:3306/db_api` |
| `SECRETS_KEY` | 64 hexadecimal characters (`openssl rand -hex 32`) that encrypt stored secrets; changing it makes them unreadable |
| `API_KEY` | Bearer key of the operator endpoints, such as company registration and `/metrics` |

Compose fails when one of them is unset, and writes each one as a file under `/run/secrets`, mode `0400` and owned by
the user of the only service that reads it: MariaDB reads the two database passwords, the API the other three through
its `*_FILE` variables. Each secret entry sets `uid` and `gid` because Compose then gives the file to the container's
`user`; without them root owns it and the non-root service cannot read it. Keep every secret non-empty: Compose skips
an empty value, so the service either finds no file and stops, or keeps the file of an earlier run. Compose does not
recreate a container when only a secret's value changes, so rotate a secret with
`infisical run -- docker compose up -d --force-recreate`.

`APP_URL`, `ENABLE_API_REGISTER`, `ALLOW_PUBLIC_DOWNLOAD`, `CORS_ALLOWED_ORIGINS`, `TRUSTED_PROXIES`, `MAIL_HOST`,
`MAIL_PORT`, `MAIL_USERNAME`, `MAIL_ENCRYPTION`, `MAIL_FROM_ADDRESS`, `MAIL_FROM_NAME` and `RUST_LOG` pass through to the
API when they are set; `API_PORT` changes the published port. Add the origin of the administration UI to
`CORS_ALLOWED_ORIGINS` when it calls the API from another origin.

The API keeps documents, certificates and daily logs in the `storage` volume and MariaDB its data in the `mariadb`
volume. MariaDB is reachable only from the API, on an internal network. `GET /health` answers `{"status":"ok"}` while
the database is reachable.

Every container runs as a non-root user with all capabilities dropped, `no-new-privileges`, and CPU, memory and
process limits. The test containers have read-only root filesystems. MariaDB and the API keep writable ones only because
Compose cannot hand environment-sourced secrets to a read-only container; as non-root users they can still write only
to the few folders their image gives them: data, logs, sockets and temporary files.

### Behind the frontend's nginx

The rate limit counts requests per client address. With `TRUSTED_PROXIES` empty, the default, the API uses the address
of the TCP connection and ignores `X-Forwarded-For`; behind a reverse proxy every browser would then share the proxy's
quota. When the frontend's nginx reaches the API through the published port (its `API_ORIGIN` is
`http://host.docker.internal:8080`), every connection arrives from the gateway of the `egress` network, as Docker
Desktop 29 publishes ports. Once the stack has started, trust that address:

```sh
TRUSTED_PROXIES="$(docker network inspect tax-colombia-backend_egress --format '{{(index .IPAM.Config 0).Gateway}}')" \
  infisical run -- docker compose up -d --force-recreate
```

The API then reads `X-Forwarded-For` from the right and takes the first address that is not a trusted proxy. That
also trusts any other program on this machine that calls `127.0.0.1:8080` directly, because it arrives from the same
gateway. When nginx and the API share a Docker network instead, trust only nginx's address or that network's range.

### Default SMTP account

Companies normally configure their own SMTP account through the API. To give the server a default account, set the
`MAIL_*` variables and add the password as one more secret in a `compose.override.yml`:

```yaml
services:
  api:
    environment:
      MAIL_PASSWORD_FILE: /run/secrets/mail_password
    secrets:
      - source: mail_password
        uid: "10001"
        gid: "10001"
        mode: 0400
secrets:
  mail_password:
    environment: MAIL_PASSWORD
```

## Test

```sh
docker compose run --rm test
```

The `test` service builds the current tree and runs every gate in containers, against a throwaway MariaDB from the same
file that lives in memory, has no password and is reachable only from the test container. It stops at the first
failure and exits non-zero:

1. `cargo fmt --check`
2. `cargo clippy --locked --all-targets -- -D warnings`, then the same check as JSON into `/reports/clippy.json`
3. `cargo llvm-cov clean --workspace`, then `cargo llvm-cov --locked --remap-path-prefix --no-report`,
   `cargo llvm-cov report --remap-path-prefix --fail-under-lines 100`, and the LCOV report into `/reports/lcov.info`
4. `cargo audit`
5. `cargo publish --dry-run --locked`

CI runs exactly that command. The Cargo registry and target directory stay in the `cargo-home` and `cargo-target`
volumes between runs; `docker compose --profile test down -v` removes them and stops the test database. No container
mounts the Docker socket.

### Native runs

The toolchain is pinned in `rust-toolchain.toml`; coverage needs `cargo-llvm-cov` and the audit `cargo-audit`. The same
gates run natively:

```sh
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo llvm-cov clean --workspace
cargo llvm-cov --locked --fail-under-lines 100
cargo audit
cargo publish --dry-run --locked
```

The integration tests in `tests/api` need MariaDB. Set `DIAN_SERVER_TEST_MYSQL` to the base URL of a server without a
database name, for example `mysql://root@127.0.0.1:3306`; that account creates and drops databases and reads
`information_schema.PROCESSLIST` and `SHOW GLOBAL STATUS`. Without it, the first test that needs MariaDB starts the
`dian-server-tests-mariadb-11.8.10` container with Docker: read-only, without capabilities, data in memory, and
published only on `127.0.0.1`. It is reused while it runs; remove it with
`docker rm -f dian-server-tests-mariadb-11.8.10`.

Each test process creates its own `dian_test_<pid>_<nanos>` database. Databases older than six hours, left behind by
interrupted runs, are dropped. The DIAN SOAP service, the DIAN web pages, the SMTP server, the webhook receivers and
the WhatsApp provider are fake servers that the tests start on `127.0.0.1`; `/bin/sh` and `/usr/bin/true` stand in for
`pdftotext`.

### SonarQube

The gates write `lcov.info` and `clippy.json` to `/reports`. Mount a host folder there and scan:

```sh
docker compose run --rm -v "$PWD/target/sonar:/reports" test
sonar-scanner
```

`sonar-project.properties` declares the project `tax-colombia-backend` and imports both reports instead of running
Clippy again. The report paths are relative to the repository, so the scan works on the host.

## Configuration

The server reads environment variables. Every secret also accepts a `_FILE` form that names a file holding the value:
the file is read once at startup, may hold at most 64 KiB, and loses its trailing line breaks. Setting both forms of
the same secret stops the server; an empty variable counts as unset. Errors name the variable and never print a
secret's value.

| Variable | Default | Meaning |
|---|---|---|
| `DATABASE_URL`, `DATABASE_URL_FILE` | required | MariaDB or MySQL URL of the apidian-compatible database |
| `SECRETS_KEY`, `SECRETS_KEY_FILE` | required | 64 hexadecimal characters that encrypt stored secrets |
| `API_KEY`, `API_KEY_FILE` | unset | Bearer key of the operator endpoints; unset disables them |
| `MAIL_PASSWORD`, `MAIL_PASSWORD_FILE` | empty | Password of the default SMTP account |
| `BIND_ADDRESS` | `0.0.0.0:8080` | Listening address |
| `STORAGE_PATH` | `storage` | Folder for document files and daily logs |
| `APP_URL` | `http://127.0.0.1:8080` | Public URL written in links and emails |
| `PDFTOTEXT_PATH` | unset | `pdftotext` binary that reads RUT PDFs; unset disables RUT extraction |
| `ENABLE_API_REGISTER` | `true` | Allows company registration through the API |
| `ALLOW_PUBLIC_DOWNLOAD` | `false` | Serves `/api/download/{nit}/{file}` without authentication |
| `DIAN_PRODUCTION_URL`, `DIAN_HABILITATION_URL` | DIAN `vpfe` and `vpfe-hab` services | DIAN web services |
| `DIAN_CATALOG_PRODUCTION_URL`, `DIAN_CATALOG_HABILITATION_URL` | `catalogo-vpfe` and `catalogo-vpfe-hab` | DIAN public document catalog |
| `DIAN_WEBSITE_URL` | `https://www.dian.gov.co` | Source of the exchange rates |
| `MAIL_HOST`, `MAIL_PORT`, `MAIL_USERNAME`, `MAIL_ENCRYPTION`, `MAIL_FROM_ADDRESS`, `MAIL_FROM_NAME` | empty, `587`, empty, `tls`, empty, empty | Default SMTP account; a company's own account takes precedence |
| `VALIDATE_BEFORE_SENDING` | `false` | Rejects a document number that was already issued before it reaches DIAN |
| `SAVE_RESPONSE_DIAN_TO_DB` | `false` | Stores the DIAN response with each document |
| `APPLY_SEND_CUSTOMER_CREDENTIALS` | `true` | `true` emails customers their portal credentials when a request sets `sendmail`; `false` only when it sets `send_customer_credentials` |
| `CORS_ALLOWED_ORIGINS` | empty | Comma-separated origins allowed to call the API from browsers |
| `MAX_BODY_BYTES` | `16777216` | Largest accepted request body |
| `RATE_LIMIT_PER_MINUTE` | `60` | Requests per minute and client IP address |
| `TRUSTED_PROXIES` | empty | Comma-separated IP addresses or CIDR ranges of reverse proxies whose `X-Forwarded-For` is believed; requests from any other address are counted by their connection address, so the header cannot be spoofed |
| `OUTBOUND_ALLOW_PRIVATE_TARGETS` | `false` | Lets webhooks and company SMTP servers use private network addresses |
| `COMPANY_DIRECTORY_URL` | einforma company list | Directory used to look up companies by name |
| `RUST_LOG` | `info` | Log filter |
| `DIAN_SERVER_TEST_MYSQL` | unset | Tests only: MariaDB server for the integration tests |

At startup the server applies the `dian-db` migrations and fills the DIAN catalogs while it holds a MariaDB lock, so
several replicas can start at once. Databases migrated by earlier releases keep working: the `_sqlx_migrations` rows 1
(`apidian`) and 2 (`webhooks`) match the migrations `dian-db` ships, and a test pins their checksums.

## Release

A `v<version>` tag equal to the version in `Cargo.toml` runs the full test suite, then publishes `dian-server` to
crates.io from the protected `release` environment through trusted publishing, without long-lived registry tokens.
crates.io only lets you configure trusted publishing for a crate that already exists, so the first version was
published once by hand.

Without Docker, `cargo install dian-server --locked` builds the same server. It needs MariaDB and reads the
configuration above; RUT extraction also needs `PDFTOTEXT_PATH`.

## License

MIT, see [LICENSE](LICENSE). Portions are derived from apidian by Factura Latam.
