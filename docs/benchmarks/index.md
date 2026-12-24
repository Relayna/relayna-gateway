# Release benchmark history

Every Gateway version starting with **v0.1.49** must have a completed benchmark
run and a versioned results document before its version bump is merged or its
release is tagged/published. This includes patch, security, documentation and
tooling releases. [Contributor requirements](https://github.com/Relayna/relayna-gateway/blob/main/AGENTS.md#release-benchmarks)
define the release gate.

The owner explicitly waived completion for [v1.0.2](v1.0.2.md) on 4 November
2026. That release-specific exception does not change the default policy or
establish a new capacity result.

| Version | Runtime architecture | Coverage | Results |
| --- | --- | --- | --- |
| v1.13.0 | Native amd64, separate hosted runners | 204 audited trials, 16/18 HTTP-clean confirmations | [Versioned results](v1.13.0.md) |
| v1.12.1 | Native amd64, separate hosted runners | 250 audited trials, 13/18 HTTP-clean confirmations | [Versioned results](v1.12.1.md) |
| v1.12.0 | Native amd64, separate hosted runners | 216 audited trials, 16/18 HTTP-clean confirmations | [Versioned results](v1.12.0.md) |
| v1.11.1 | Native amd64, separate hosted runners | 246 audited trials, 11/18 HTTP-clean confirmations | [Versioned results](v1.11.1.md) |
| v1.11.0 | Native amd64, separate hosted runners | 262 audited trials, 15/18 HTTP-clean confirmations | [Versioned results](v1.11.0.md) |
| v1.10.0 | Native amd64, separate hosted runners | 224 audited trials, 15/18 HTTP-clean confirmations | [Versioned results](v1.10.0.md) |
| v1.9.1 | Native amd64, separate hosted runners | 246 audited trials, 13/18 HTTP-clean confirmations and two comparisons against v1.9.0 | [Versioned results](v1.9.1.md) |
| v1.9.0 | Native amd64, separate hosted runners | 241 audited trials, three HTTP-clean confirmations per size, matched 5 MiB comparison with v1.8.0 | [Versioned results](v1.9.0.md) |
| v1.8.0 | Native amd64, separate hosted runners | 226 audited trials, three resource-stable confirmations per size | [Versioned results](v1.8.0.md) |
| v1.7.1 | Native amd64, separate hosted runners | 259 audited trials, three resource-stable confirmations per size | [Versioned results](v1.7.1.md) |
| v1.7.0 | Native amd64, separate hosted runners | 254 audited trials, three resource-stable confirmations per size | [Versioned results](v1.7.0.md) |
| v1.6.0 | Native amd64, separate hosted runners | 239 audited trials, three clean confirmations per size, matched v1.5.0 comparison | [Versioned results](v1.6.0.md) |
| v1.5.0 | Native amd64 | 265 audited resource trials, same-runner v1.4.0 comparison and mixed-body waiter trials | [Versioned record](v1.5.0.md) |
| v1.4.0 | Native amd64, separate hosted runners | 263 audited resource trials; six sizes, three stable confirmations each; controlled comparison and durable evidence complete | [Versioned results](v1.4.0.md) |
| v1.3.0 | Native amd64, separate hosted runners | 207 fresh-pod resource trials; three stable confirmations per size; six clean same-runner comparison trials | [Results and validation](v1.3.0.md) |
| v1.2.0 | Native amd64, separate hosted runners | Corrected runtime: 254 fresh-pod trials; six sizes, three resource-stable confirmations each; failures and earlier attempts retained | [Versioned results](v1.2.0.md) |
| v1.0.2 | Native amd64 partial runs | Owner waived completion; no completed six-size resource study or new capacity claim | [Validation and waiver](v1.0.2.md) |
| v1.0.1 | Native amd64, separate hosted runners | 212 fresh-pod trials; six sizes, three clean confirmations each; finite bounds and retained OOMs | [Versioned results](v1.0.1.md) |
| v1.0.0 | Native arm64 | Full six-size study, 179 resource trials, matched latency and ten-minute protocol checks | [Results and evidence](v1.0.0.md) |
| v0.1.49 | Native amd64 | Full 5/10/20/40/80/100 MiB resource search; 217 trials | [Results and interactive report](v0.1.49.md) |

## Focused development comparisons

- [Body-buffer allocation, runtime 00e996b (native arm64)](body-buffer-allocation-00e996b.md):
  matched 5/10 MiB bodies at 16/32/40/64/128 slots, three fresh-pod trials per
  setting and version. Includes raw evidence, OOMs and admission outcomes;
  this focused comparison does not replace the six-size release gate.

## Required protocol

Use the [source benchmark CLI](https://github.com/sarattha/relayna-gateway/blob/main/benches/body-admission/README.md)
on native amd64 or arm64, including Apple Silicon. Each trial uses two fresh
Gateway pods, each limited to **2 CPUs / 1 GiB**, with a **512 MiB body budget**.
Run the full adaptive resource search for all six sizes, with at least three
fresh-pod trials per confirmed setting. Smoke tests verify tooling but cannot replace this search.

```sh
scripts/bench-body-admission run --build \
  --body-mib 5 10 20 40 80 100 --repetitions 3 \
  --output target/release-benchmarks/vX.Y.Z
```

Measure a committed final candidate runtime; a subsequent runtime/build-input
change requires a new run. Results-only or documentation-only commits may follow
without rerunning an unchanged runtime. Record the measured runtime identity
separately from later documentation commits. Preserve HTML, JSON, CSV, failed trials, raw observations and exact
runtime/harness/hardware provenance in version-attributable source evidence.
Never copy a previous version's results into a new version entry.

## Add the next version

Create `docs/benchmarks/vX.Y.Z.md`, add it to this table and the MkDocs navigation,
and link it from the version's release documentation, changelog and release
notes. Include:

- Measurement date, commands, runtime source/version and image ID/digest,
  harness commit/hashes, CPU model, native architecture and Docker resources.
- All six sizes, resource caps, offered cohort and trial/confirmation counts.
- Stable slot settings or tested bounds, adjacent resource failures, peak RSS
  and cgroup memory, remaining memory headroom, OOMs and restarts.
- Success latency p50/p95/p99, rejection latency, elapsed time, verified bodies,
  HTTP 503s and transport errors, with links to per-trial distributions.
- Interactive HTML and raw JSON/CSV/evidence links, failed/incomplete/censored
  observations, and comparison with the preceding version where comparable.

A run completes when its experiment and evidence are valid, including expected
admission 503s and resource-boundary OOM trials. Setup errors, missing admitted
responses and incomplete measurements must be repaired/rerun before release.
A finite search without an adjacent boundary remains a tested lower bound.
Label architecture, hardware, cohort and methodology differences explicitly;
resource edges need production headroom and are not recommended defaults.
