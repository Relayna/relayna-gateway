# Gateway v1.12.1 benchmark evidence

Six adaptive searches on native amd64 measured Gateway and harness commit
`7ee7dd8ccf294f297fd199a1f2378d553621b8ec`. The 250 trials used two fresh Gateway pods
per trial with 2 CPUs, 1 GiB of memory and a 512 MiB serialized-body budget per pod.

Open `gateway-1.12.1-benchmarks.html` to explore the results. Keep the files
together for working links to JSON, CSV, the audit, and raw evidence.
The main archive includes 2643 files with all trial results, checkpoints,
failed resource trials, pod observations and setup logs. The packager
removed credentials from 1000 database URL entries in synthetic benchmark snapshots.
It preserved the measurement fields.

Verify these files with `shasum -a 256 -c gateway-1.12.1-evidence-SHA256SUMS`.
To reanalyze the raw data, extract the main archive beside this script.
From the measured Gateway source checkout, run the following command
with Python 3.11 or later, setting EVIDENCE to this directory.

```sh
python3 "$EVIDENCE/gateway-1.12.1-audit.py" --audit-only \
  --commit 7ee7dd8ccf294f297fd199a1f2378d553621b8ec
```
