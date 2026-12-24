# Security Exceptions

Relayna Gateway CI treats dependency advisories, denied licenses, committed
secrets, high or critical filesystem/image vulnerabilities, and Semgrep
security findings as blocking by default.

The production runtime's package reduction and all 12 CVEs reported in
[issue #149 are documented separately](runtime-image-security.md). Image gates
include unfixed findings. One temporary image assessment applies only after
the runtime inventory check below passes.
The [current runtime inventory](runtime-image-security.md#current-runtime-packages)
includes the Debian fixes for the previous zlib and OpenSSL findings.

## Exception Requirements

Allowed exceptions must be narrow, temporary, and documented before an ignore is
added to `.trivyignore`, `deny.toml`, `.gitleaks.toml`, `.semgrep.yml`, or a
workflow-level allowlist.

Each exception must include:

| Field | Requirement |
| --- | --- |
| Finding | Scanner and finding ID or rule name. |
| Owner | Person or team responsible for removing the exception. |
| Reason | Why the finding is not exploitable or cannot be fixed immediately. |
| Tracking link | Issue, PR, advisory, or vendor link. |
| Expiration | Date when the exception must be removed or reapproved. |

## Active Exceptions

| Finding | Owner | Reason | Tracking | Expires (UTC) |
| --- | --- | --- | --- | --- |
| Trivy `CVE-2026-146838` | Relayna Gateway maintainers | Debian 13 has no fixed stable package. The checked image has neither the affected locale data nor either converter. The [runtime check](runtime-image-security.md#cp1255-and-cp1258) verifies the exact Debian inventory and issues a temporary OpenVEX statement only for the observed amd64 or arm64 `libc6` version `2.41-12+deb13u6` on Debian 13.8. | [Debian tracker](https://security-tracker.debian.org/tracker/CVE-2026-146838) · [Upstream change](https://github.com/bminor/glibc/commit/622b721b2376ca512bcc4e671c26f1de9555d9a8) | 2027-01-23 |

Remove this assessment as soon as the pinned stable base provides the fix.
Beginning on the expiry date the check issues no disposition, so any remaining
High or Critical finding blocks the image again. Do not reuse the assessment
for the upstream base, an older Gateway build or a customized image.

## Retired chrono exception

The exception for [RUSTSEC-2026-0543](https://rustsec.org/advisories/RUSTSEC-2026-0543.html)
expired on December 18, 2026. Gateway and SQLx now use `time`. A local
patch to Pingora 0.9.0 uses its existing `httpdate` formatter for the cached
HTTP Date header. The patch is under `vendor/pingora-core`. Review it on
each Pingora update and remove it when the
[upstream replacement](https://github.com/cloudflare/pingora/issues/1131)
is released. The workspace bans `chrono` to catch reintroduction through
any dependency.

No database migration or Redis reset is required. Existing UTC timestamps,
usage cursors and rate-limit and budget keys remain valid. Verify the
locked dependency graph with `cargo deny --workspace --all-features --locked check`.

## Scanner settings pending review

An ignore in a scanner configuration does not extend an expired approval.
The December 13, 2026 review found that `deny.toml` still suppresses maintenance
warnings for `derivative`, `rustls-pemfile` and `unsafe-libyaml`. Five historical
fingerprints in `.gitleaksignore` still matched under Gitleaks 8.30.1. These
suppressions need review before they can be treated as approved exceptions.

## Local Tooling

Local history scans cover the complete current branch ancestry with
`gitleaks detect --source . --redact --log-opts='--full-history HEAD'`, including
merged parents. This scans the full history the branch can publish; it does not
include unrelated worktree branches or local orchestration checkpoint refs.
No detection rules or current-branch commits are excluded by this scope. CI pins
Gitleaks 8.30.1 so its support for the repository's global allowlist syntax
matches local verification.

Install the local security tools when you need to reproduce CI:

```bash
cargo install cargo-audit --locked
cargo install cargo-deny --locked
cargo install cargo-machete --locked
cargo install cargo-nextest --locked
```

Install Trivy, Gitleaks, and Semgrep with your package manager or their
upstream installers. Then run:

```bash
make security
```

For image scanning, build an image and pass its tag explicitly:

```bash
docker build -t relayna-gateway:local .
make security-image IMAGE=relayna-gateway:local
```
