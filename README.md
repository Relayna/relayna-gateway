# Gateway v1.8.0 benchmark evidence

Six native amd64 adaptive searches measured Gateway and harness commit
`4f39b27b75e22ab0bc1dd9041e29427bf89def92` on December 3, 2026. Each trial
used two fresh Gateway pods. Each pod had 2 CPUs, 1 GiB of memory, and a
512 MiB serialized-body budget.

The HTML report links to combined JSON and CSV, the audit, and the compressed
archive with the original per-size reports, raw observations, checkpoints,
and failed trials. From the measured repository checkout, place the audit
script beside the extracted size directories and run it to reanalyze the
observations.

Verify the files with `shasum -a 256 -c gateway-1.8.0-evidence-SHA256SUMS`.
