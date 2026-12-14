# Security policy

## Reporting a vulnerability

Report vulnerabilities privately through the repository's **Security** tab (**Report a vulnerability**). Do not open
public issues for them.

## Secrets

- No secret is stored in this repository, its image, its Compose file or the published crate, not even a default or a
  throwaway test value. Tests generate their keys, passwords and certificates at run time.
- Running services receive their secrets through Compose `secrets:` whose source is an environment variable, injected
  by a secret manager: `infisical run -- docker compose up`. Compose refuses to start when a secret variable is unset.
- Secrets reach the containers as files under `/run/secrets`, mode `0400` and owned by the consuming user, and the
  programs read them through `*_FILE` variables: `MARIADB_PASSWORD_FILE`, `MARIADB_ROOT_PASSWORD_FILE`,
  `DATABASE_URL_FILE`, `SECRETS_KEY_FILE` and `API_KEY_FILE`.
- Every secret must be non-empty: Compose skips an empty value, so the service finds no file and stops, or keeps the
  file of an earlier run. Compose does not recreate a container when only a secret's value changes, so rotation is
  `infisical run -- docker compose up -d --force-recreate`.
- The server never prints a secret: configuration errors name the variable but leave out its value, which tests check,
  and the encryption key has a redacted debug form.
- The test database has no password. It is ephemeral, kept in memory and reachable only from the test container on an
  internal network.
- `.gitleaks.toml` is the secret policy. CI scans the whole history with it on every push and pull request.

## Containers

Images are pinned by tag and digest. Containers run as non-root users with every capability dropped,
`no-new-privileges`, CPU, memory and process limits, and no Docker socket. MariaDB is never published outside its
internal network, and the API is published on `127.0.0.1` only. The test containers run on read-only root
filesystems. MariaDB and the API keep writable ones only because Compose cannot place environment-sourced secrets in a
read-only container; as non-root users they can still write only to the few folders their image gives them: data,
logs, sockets and temporary files.

## Client addresses

The rate limit keys on the client address, which the API resolves in one place. It believes `X-Forwarded-For` only
when the TCP peer is in `TRUSTED_PROXIES`, which is empty by default; then it walks the header from the right and takes
the first address that is not a trusted proxy, and falls back to the peer when the header is missing, malformed or holds
only trusted proxies. A client that connects directly therefore cannot choose its own address.

## Supply chain and releases

- `Cargo.lock` is committed and used with `--locked`.
- Dependabot proposes Cargo, Rust toolchain, Docker, Docker Compose and GitHub Actions updates after a seven-day
  cooldown.
- Actions are pinned by commit SHA and every workflow starts with read-only permissions. The coverage and audit tools
  of the test image are downloaded with pinned SHA-256 checksums.
- The crate is published only from GitHub Actions through crates.io trusted publishing (OIDC), after the CI workflow
  passes, from the `release` environment. crates.io requires a token for the first publication of a new crate; that
  token should be short-lived, scoped to `dian-server`, injected with `infisical run` and revoked afterwards.

## Known advisories

`cargo audit` ignores two advisories in `.cargo/audit.toml`:

- [RUSTSEC-2026-0194](https://rustsec.org/advisories/RUSTSEC-2026-0194) and
  [RUSTSEC-2026-0195](https://rustsec.org/advisories/RUSTSEC-2026-0195) report denial of service in `quick-xml` 0.38
  when it parses untrusted XML. `dian-pdf` pulls it in through `typst` → `hayagriva` → `citationberg`, which uses it
  only to read CSL bibliography styles. `dian-pdf` compiles its own embedded templates, which never cite or load a
  bibliography, and passes document data as values, never as Typst source, so that code cannot be reached. The latest
  `citationberg` (0.7.0) still requires `quick-xml` 0.38; remove both entries as soon as a release moves to 0.41 or
  later.

`cargo audit` also prints "unmaintained" warnings, which report no vulnerability: `bincode`, `paste`, `rustybuzz`,
`ttf-parser`, `unsafe-libyaml` and `yaml-rust` come from `typst`, and `chrono` is used by this crate and by `sqlx`.
