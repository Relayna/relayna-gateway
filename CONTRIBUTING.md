# Contributing

Thanks for working on Relayna Gateway. Read [the architecture](docs/architecture.md)
and the relevant feature documentation before changing behavior, APIs,
configuration, storage, or operational workflows.

## Local setup

Install the Rust stable toolchain with `rustfmt` and `clippy`:

```bash
rustup toolchain install stable
rustup component add rustfmt clippy
```

Gateway development commonly needs PostgreSQL, Redis, and a LiteLLM or
OpenAI-compatible upstream. Do not commit provider keys, LiteLLM master keys,
internal service tokens, raw Relayna virtual keys, or prompt payloads.

## Common commands

Run the standard Rust checks from the repository root:

```bash
cargo fmt --all --check
cargo clippy --workspace --all-targets --all-features -- -D warnings
cargo test --workspace --all-features
```

The root Makefile wraps those commands:

```bash
make check
make format
make lint
make test
```

## Development workflow

1. Keep changes focused and aligned with the documented architecture.
2. Use the crate/module ownership described in `AGENTS.md`.
3. Add or update tests when behavior changes.
4. Update docs when public routes, configuration, policy, usage, deployment, or
   operational behavior changes.
5. Run the relevant verification commands before opening a PR.

## Compatibility

Treat these surfaces as compatibility-sensitive:

- Public HTTP routes, response shapes, status codes, and headers.
- Virtual key format, authentication behavior, and secret handling.
- Policy decisions for routes, models, providers, streaming, tools, and task
  execution.
- PostgreSQL schemas, migrations, usage event fields, and query behavior.
- Redis keys, counters, TTLs, rate limits, and budget state.
- LiteLLM/provider proxy semantics and streaming behavior.
- Relayna runtime integration contracts.
- Environment variables, deployment configuration, and telemetry fields.

Compare affected surfaces with the latest release tag. Preserve released
contracts and durable state or provide a tested migration. You can simplify
unreleased interfaces directly unless consumers already rely on them.

## Pull requests

- Use `.github/PULL_REQUEST_TEMPLATE/pull_request_template.md`.
- Include what changed, why it changed, compatibility or migration notes, and
  the commands or manual checks you ran.
- Keep provider credentials, raw virtual keys, prompts, and internal service
  tokens out of PR descriptions, logs, screenshots, and test fixtures.
- Call out any residual risk around streaming, buffering, cancellation,
  metering accuracy, migration rollout, or secret redaction.

## Release benchmarks

Use the Git tag as the GitHub release title. Attach only `CHANGELOG.md` and the
SPDX SBOM to releases, alongside GitHub's automatic source archives. Publish
benchmark reports, supporting evidence, and screenshots through documentation
hosting; keep them out of the release asset list.

Starting with **v0.1.49**, every version bump requires fresh body-admission
benchmarks and versioned results, including patch, security, docs, and tooling
releases. Do not mark a release ready, merge its version bump, tag it, or publish
it while execution or documentation is incomplete.

- Follow `benches/body-admission/README.md` using `scripts/bench-body-admission`.
  Run the full adaptive search for **5, 10, 20, 40, 80, and 100 MiB JSON**, with
  at least **three fresh-pod trials per confirmed setting**, two Gateway pods,
  and per-pod limits of **2 CPUs / 1 GiB memory / 512 MiB serialized-body
  budget**. Smoke/pilot runs do not satisfy this requirement.
- Measure the committed final candidate after version/runtime changes, using
  `--build` or an immutable `--image`. Record the runtime commit, resolved image
  ID/digest, and harness provenance. Runtime/build input changes require a new
  run; later results-only or documentation-only commits may follow separately.
- Run natively on amd64 or arm64, including Apple Silicon. Host, Docker, image,
  and kind node architectures must match. Record host/CPU model (or explicitly
  unavailable), Docker resources, architecture, hardware, and offered cohort.
- Save local results under `target/release-benchmarks/vX.Y.Z`. Publish raw
  observations, checkpoints, HTML/JSON/CSV reports, failed trials, provenance,
  and checksums as durable version-attributable release assets or external
  artifacts. Keep credentials and kubeconfigs out. Preserve earlier evidence;
  historical reports remain accessible through pinned Git revisions.
- Add `docs/benchmarks/vX.Y.Z.md`; link it from the benchmark index, MkDocs
  navigation, release documentation, changelog, and release notes. Link the
  interactive HTML and raw JSON/CSV evidence. Include commands/date, exact
  runtime/harness identity, architecture/hardware, caps, sizes, offered cohort,
  repetitions, slots, peak RSS/cgroup memory and headroom, success latency
  p50/p95/p99, rejection latency, elapsed time, verified successes, 503s,
  transport errors, OOMs, and restarts. State missing/censored measurements.
- Compare preceding versions only when conditions are comparable; explain
  regressions and hardware/cohort/method differences. Distinguish repeated
  adjacent resource edges from finite lower bounds or incomplete searches.
  Observed edges need production headroom; expected admission 503s and
  intentional resource-boundary OOMs remain results. Retain failure reports,
  fix invalid/non-resource failures, and rerun into a new directory.

The immutable baseline is documented in `docs/benchmarks/v0.1.49.md`. Older
releases do not require retrospective reruns; earlier-version measurements do
not substitute for a new version's run.
