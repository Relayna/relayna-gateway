# Relayna Gateway

Gateway authenticates callers, applies policy and routes AI traffic. Follow
the request through the [architecture](docs/architecture.md) before changing
who can call a service or how usage is recorded.

## Where to work

Under `crates/`, keep policy and pricing in framework-independent
`gateway-core`. Axum control routes belong in `gateway-api` and Pingora
traffic in `gateway-proxy`. Use `gateway-store` for PostgreSQL and Redis,
and `gateway-telemetry` for metrics, traces and redaction.

- Strip client credentials before forwarding. Keep keys, tokens and prompts
  out of logs, fixtures and screenshots. Exercise both allowed and denied requests.
- Preserve streaming, cancellation and metering on failure. Check changes
  against the latest release and test migrations for durable state.
- For the [Admin UI](SKILLS.md), edit `crates/gateway-api/admin-ui/` and
  regenerate the checked-in assets. Preserve the public `/admin-ui` paths.

## Verify the change

Run from the repository root. Add a regression test for changed behavior
and update the matching operator guide.

- Run `make verify` for Rust, migrations or build changes. Point `DATABASE_URL`
  and `REDIS_URL` at disposable test services for integration coverage.
- For UI changes run `npm ci`, `npm run build:admin-ui`, `npm run typecheck:admin-ui`,
  `npm test` and `npm run test:react:coverage`. Check desktop and mobile.
- For docs or metadata install MkDocs Material and run
  `make metadata-check docs-check`.

## Release benchmarks

Every version bump requires [fresh benchmarks](CONTRIBUTING.md#release-benchmarks)
on the final candidate before merge or tagging. Publish evidence through the
docs site. Only the changelog and SPDX SBOM belong on the GitHub release.

## Tstack skills

Use these [repository skills](.agents/README.md) when the user explicitly
requests a workflow. Read the matching `.agents/skills/<name>/SKILL.md`
before acting. For example, for `$file-pr` read
[the PR instructions](.agents/skills/file-pr/SKILL.md) and honor a request
for a draft.

- Use `$catch-up` to reassess earlier work, `$modernize` to update an aging
  PR, or `$takeover` to continue someone else's work with credit.
- Use `$file-pr` to open a PR, `$leaving-pr-comments` to format authorized
  comments, and `$babysit-pr` to follow checks and reviews.
- Use `$full-stop` to prepare a PR for human merge. Use `$full-send` only
  when the user explicitly authorizes merging.

Keep this repository's verification and approval requirements in force.
A skill cannot grant permission to publish, close, force-push or merge.
