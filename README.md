# Gateway v1.9.0 benchmark evidence

Six adaptive searches on native amd64 measured Gateway and harness commit
`86f8cbe23090944641dd54f948c12cc681c84c02`. The 241 trials used two fresh Gateway pods
per trial with 2 CPUs, 1 GiB of memory and a 512 MiB serialized-body budget per pod.

Open `gateway-1.9.0-benchmarks.html` to explore the results. Keep the files
together for working links to JSON, CSV, the audit, and raw evidence.
The main archive includes 2542 files with all trial results, checkpoints,
failed resource trials, pod observations and setup logs. The packager
removed credentials from 964 database URL entries in synthetic benchmark snapshots.
It preserved the measurement fields.

Verify these files with `shasum -a 256 -c gateway-1.9.0-evidence-SHA256SUMS`.
To reanalyze the raw data, extract the main archive beside this script.
The additional workflow files describe separate runs excluded from the six searches. Extract their archives separately and copy the extras JSON as extras.json next to the script.
Copy the baseline manifest as baseline-manifest.json alongside extras.json. Run with --comparison-only and the same --commit to check the three trials of each version.
From the measured Gateway source checkout, run the following command
with Python 3.11 or later, setting EVIDENCE to this directory.

```sh
python3 "$EVIDENCE/gateway-1.9.0-audit.py" --audit-only \
  --commit 86f8cbe23090944641dd54f948c12cc681c84c02
```
