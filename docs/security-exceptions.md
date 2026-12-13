# Security Exceptions

Relayna Gateway CI treats dependency advisories, denied licenses, committed
secrets, high or critical filesystem/image vulnerabilities, and Semgrep
security findings as blocking by default.

The production runtime's package reduction and all 12 CVEs reported in
[issue #149 are documented separately](runtime-image-security.md). Image gates
include unfixed findings. There are no active runtime image exceptions.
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

| Finding | Owner | Reason | Tracking link | Expiration |
| --- | --- | --- | --- | --- |
| `cargo deny` `RUSTSEC-2026-0543` (`chrono`) | Relayna Gateway maintainers | RustSec reports that `chrono` is unmaintained and lists no patched version. Gateway and SQLx use it for timestamps, and Pingora 0.9 still requires it for HTTP dates. Remove this exception after replacing Gateway and SQLx usage and upgrading to a Pingora release that drops `chrono`, or reapprove it at expiry. | [RustSec advisory](https://rustsec.org/advisories/RUSTSEC-2026-0543.html), [Pingora replacement](https://github.com/cloudflare/pingora/issues/1131) | 2026-12-18 |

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
