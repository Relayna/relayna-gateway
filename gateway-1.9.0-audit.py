#!/usr/bin/env python3
"""Reanalyze and package the Gateway release's six native adaptive searches.

Use the measured source checkout as your current directory. Extract artifacts
into <size>mib beside this script. Pass --archive <sha> after committing
publication/ as an external archive. The script performs no Git writes.
"""
import argparse
import base64
import csv
import gzip
import hashlib
import io
import json
from pathlib import Path
import re
import runpy
import subprocess
import sys
import tarfile
import tempfile
import tomllib
from unittest.mock import patch

sys.dont_write_bytecode = True
if not __debug__:
    raise SystemExit('Python assertions must be enabled to audit evidence.')
REPO = Path.cwd().resolve()
HERE = Path(__file__).resolve().parent
HARNESS = REPO/'benches/body-admission'
sys.path.insert(0, str(HARNESS))
import capacity_sweep as sweep
import capacity_report as report

SIZES = (5, 10, 20, 40, 80, 100)
VERSION = '1.9.0'
PREVIOUS = '1.8.0'
BASELINE = 'ghcr.io/relayna/relayna-gateway@sha256:4cfd8db1c5dcee48e17f73b33e33379141a364ddb3602f39f9908975d1a542d1'
BASELINE_COMMIT = '2556ffa2c07f4a96b51462c240a9edbd92d330c6'
PREV_ARCHIVE = '5259c9761fc7ce1b7733763162a4484f6d83a63f'
GITHUB = 'https://github.com/Relayna/relayna-gateway'
SITE = 'https://relayna.github.io/relayna-gateway/assets/releases'
POLICY = runpy.run_path(str(REPO / 'scripts/validate-release-evidence.py'))
CAPS = POLICY['CAPS']
TIMES = dict(client_deadline_ms=180000, condition_timeout_seconds=300, trial_timeout_seconds=600)
WORKFLOW = re.compile('Body admission amd64 / (5|10|20|40|80|100) MiB / full / source build')
RAW_FILE = re.compile(r'[\w.-]+\.(json|log|html|csv|txt)')
PG = re.compile(rb'postgres(?:ql)?://[^\s"@:]+:[^\s"@]+@')
SENSITIVE = re.compile(
    rb'(?:op|rk|sk)_(?:live|test)_[a-zA-Z0-9_-]{10,}|sk-[A-Za-z0-9_-]{20,}|'
    rb'(?:gh[pousr]_|github_pat_)[A-Za-z0-9_-]{12,}|'
    rb'(?:Bearer |bearer |Basic |basic )[A-Za-z0-9_.=-]{12,}|'
    rb'client-(?:certificate|key)-data:|BEGIN [A-Z ]*PRIVATE KEY|'
    rb'"(?:GATEWAY_ADMIN_TOKEN|LITELLM_SERVICE_KEY|SERVICE_TOKEN|ADMIN_TOKEN)"\s*,\s*"value"|'
    rb'"(?:raw_key|credential|service_token|admin_token|prompt|messages)"\s*:\s*(?:"[^"]{3,}"|\[)'
)


def require(ok, message):
    if not ok:
        raise ValueError(message)


def git(*args):
    return subprocess.check_output(['git', '-C', str(REPO), *args])


def sha(data):
    return hashlib.sha256(data).hexdigest()


def material(root, name):
    return json.loads((root / name).read_text())


def matches(actual, expected, context):
    for key, value in expected.items():
        if key not in actual or actual[key] != value:
            raise ValueError(f'{context} differs on {key}')


def source(commit, version, test):
    require(re.fullmatch('[a-f0-9]{40}', commit), 'Specify the full runtime SHA.')
    cargo = tomllib.loads(git('show', f'{commit}:Cargo.toml').decode())
    require(cargo['workspace']['package']['version'] == version, 'Unexpected workspace version')
    if not test:
        for refs in [(commit,), (commit,'HEAD')]:
            require(not git('diff', '--name-only', *refs, '--', *POLICY['MEASURED_PATHS']).strip(),
                    'Source differs from the measured candidate on runtime or benchmark inputs.')
    hashes = report.source_hashes(HARNESS)
    for name, checksum in hashes.items():
        require(sha(git('show', f'{commit}:benches/body-admission/{name}')) == checksum,
                f'Wrong local harness source for {name}')
    return hashes


def recorded_run(root, folder, url):
    sidecar = root / (folder.replace('/', '-') + '.source')
    if sidecar.exists():
        number = url.split('/runs/',1)[1].split('/')[0]
        require(sidecar.read_text().strip() == number, f'Workflow ID mismatch for {folder}')


def workflows(path, commit):
    runs = {}
    for entry in json.loads(path.read_text()):
        title = WORKFLOW.fullmatch(entry['displayTitle'])
        require(title is not None, 'Workflow selection contains a non-adaptive run')
        size = int(title.group(1))
        require(size not in runs, f'Choose only one successful {size} MiB run and retain retries in extras.json.')
        number = int(entry['databaseId'])
        matches(entry, dict(status='completed', conclusion='success', headSha=commit,
                            url=f'{GITHUB}/actions/runs/{number}'), f'{size} MiB workflow')
        runs[size] = {key: entry[key] for key in (
            'conclusion', 'createdAt', 'databaseId', 'displayTitle', 'headSha', 'status', 'url'
        )}
    require(sorted(runs) == list(SIZES), 'Six unique successful workflow runs are required')
    require(len({w['databaseId'] for w in runs.values()}) == len(SIZES), 'Duplicate workflow run ID')
    return [runs[s] for s in SIZES]


def extras(root):
    values = material(root, 'extras.json') if (root / 'extras.json').is_file() else []
    folders = []
    for extra in values:
        require(set(extra) <= {'kind', 'folder', 'url', 'note'}, 'Unknown extras.json field')
        require(extra['kind'] in ('failed','latency','comparison'), 'Unsupported supplemental evidence type')
        require(re.fullmatch(re.escape(GITHUB) + r'/actions/runs/\d+(?:/attempts/\d+)?', extra['url']),
                'Invalid supplemental workflow URL')
        require(extra['note'] and '\n' not in extra['note'], 'Supply a public explanation for each extra')
        if 'folder' in extra:
            folder = extra['folder']
            require(re.fullmatch(r'[\w-][\w.-]+', folder), 'Invalid supplemental directory name')
            require((root / 'extras' / folder / 'run.json').is_file(), f'Missing supplementary evidence in {folder}')
            recorded_run(root,'extras/'+folder,extra['url'])
            folders.append(folder)
        else:
            require(extra['kind'] == 'failed', 'Only a failed workflow can lack an artifact')
    existing = sorted(p.name for p in (root / 'extras').glob('*') if p.name != '.DS_Store')
    require(existing == sorted(folders), 'Each supplementary directory must occur only once in extras.json')
    return values


def hash_subset(raw, hashes, fields, source):
    require(set(raw) == set(fields), f'Incomplete or unexpected file list in {source}')
    matches(raw, {f: hashes[f] for f in fields}, source)


def audit_one(root, size, commit, hashes, fixed=None):
    folder = root / f'{size}mib' if fixed is None else root
    runtime = commit if fixed is None else fixed['source_commit']
    original = material(folder, 'report.json')
    require(original == report.collect(folder), f'{size} MiB report differs from checkpoints')
    require(original['status'] == 'completed' and not original['warnings'], f'{size} MiB run incomplete')
    meta = original['run']
    matches(meta, dict(status='completed', mode='capacity' if fixed is None else 'sweep', body_mib=[size], completed_sizes=[size],
                       native_verified=True, architecture='amd64', harness_commit=commit, harness_dirty=False,
                       errors=[], resources=CAPS, harness_sha256=hashes, **TIMES), f'{size} MiB run')
    require(meta['repetitions'] >= 3 and meta['nodes'], f'{size} MiB missing nodes or repetitions')
    require(all(node['architecture'] == 'amd64' for node in meta['nodes']), 'Non-native kind node')
    preflight = meta['preflight']
    matches(preflight, dict(ready=True, architecture='amd64', errors=[]), f'{size} MiB preflight')
    for arch in [preflight['host']['architecture'], preflight['docker']['Architecture']]:
        require(arch.lower() in ('x86_64', 'amd64'), 'Native amd64 host and Docker are required')
    require(preflight['docker']['NCPU'] > 0 and preflight['docker']['MemTotal'] > 0, 'Missing Docker resources')
    image = meta['image']
    expected = dict(architecture='amd64', source_commit=runtime,
                    reference=f"relayna-body-benchmark:{meta['run_id']}")
    if fixed:
        expected.update(fixed)
    matches(image, expected, f'{size} MiB image')
    require(re.fullmatch('sha256:[0-9a-f]{64}', image['id']), 'Missing immutable image ID')
    search = folder / f'{size}mib'
    checkpoint = material(search, 'summary.json')
    matches(checkpoint, dict(search_mode='adaptive' if fixed is None else 'fixed', body_mib=size, body_bytes=size * sweep.MIB,
                             source_commit=runtime, image=image['loaded_reference'], complete=True,
                             criterion='resource_stability', upstream_read_delay_ms=10000,
                             post_upload_delay_ms=2000, confirmation_repetitions=meta['repetitions'],
                             max_search_slots=4096, **TIMES), f'{size} MiB checkpoint')
    hash_subset(checkpoint['harness_sha256'], hashes, ['run.py','capacity_sweep.py','workload.mjs',
                                                      'mixed_workload.mjs','mock.mjs'], 'checkpoint hashes')
    selected, = original['sizes']
    if fixed is not None:
        matches(checkpoint, dict(tested_limits=[8], final_cohort_per_pod=16, confirmation_repetitions=3),
                'Same-runner setting')
        require(size == 5 and len(selected['trials']) == 3 and selected['slots'] == 8,
                'Expected three 5 MiB trials at eight slots')
        require(all(r['slots'] == 8 and r['cohort_per_pod'] == 16 for r in selected['trials']),
                'Wrong comparison cohort')
    require(selected['complete'] and selected['stable_trials'] >= 3 and not selected['error'],
            f'{size} MiB setting lacks stable confirmations')
    seen = set()
    directories = set()
    for row, raw in zip(selected['trials'], checkpoint['trials'], strict=True):
        trial_name = f"slots-{row['slots']:04}-attempt-{row['attempt']}"
        require(trial_name == row['directory'] and trial_name not in directories, 'Invalid or repeated trial directory')
        directories.add(trial_name)
        trial = search / trial_name
        context = f'{size} MiB {trial_name}'
        actual = sweep.analyze(trial, row['slots'], row['attempt'], size * sweep.MIB, row['cohort_per_pod'])
        matches(raw, actual, context)
        require(actual['resource_stable'] or actual['resource_failure'], f'{context} has a non-resource failure')
        require(row['status'] == 'completed', f'{context} is incomplete')
        names = set(actual['pod_names'])
        require(len(names) == 2 and not names & seen, f'{context} failed fresh-pod check')
        seen |= names
        env = material(trial, 'environment.json')
        matches(env, dict(source_commit=runtime, image_id=image['id'], image_architecture='amd64',
                          image=image['loaded_reference'], admission_environment={}, client_deadline_ms=180000,
                          gateway_resources=dict(cpu_limit=2, memory_limit_bytes=1024*sweep.MIB),
                          limits=[row['slots']], body_bytes=size*sweep.MIB, concurrent_per_pod=row['cohort_per_pod'],
                          load_mode='simultaneous', read_delay_ms=10000, delay_ms=2000, upload_delay_ms=0,
                          chunked=False, body_mix=None, repetitions=1), context)
        hash_subset(env['scripts_sha256'], hashes, ['mock.mjs','workload.mjs','mixed_workload.mjs'], context)
        for pod in material(trial, f"limit-{row['slots']:02}-rep-1.pods.json")['items']:
            require(pod['spec']['containers'][0]['image'] == image['loaded_reference'], f'{context} wrong pod image')
    require({p.name for p in search.glob('slots-*') if p.is_dir()} == directories, 'Checkpoint missing trial directory')
    final = [row for row in selected['trials'] if row['cohort_per_pod'] == selected['cohort_per_pod']]
    rows = [row for row in final if row['slots'] == selected['slots']]
    require(len(rows) >= 3 and all(row['resource_stable'] and not row['memory_censored'] for row in rows),
            'Incomplete or censored confirmation')
    lower_failure = any(r['resource_failure'] and r['slots'] <= selected['slots'] for r in final)
    edge = (selected['adjacent_trials'] >= 3 and selected['adjacent_oom_trials'] == selected['adjacent_trials']
            and not lower_failure)
    selected['original_label'] = selected['label']
    selected['label'] = 'confirmed resource edge' if edge else 'tested lower bound'
    if fixed is not None:
        selected['label'] = 'tested setting'
    stats = {k: selected[k] for k in ('body_mib', 'slots','stable_trials','http_clean_trials','label',
        'rss_peak_mib','cgroup_peak_mib','headroom_mib','adjacent_oom_trials','adjacent_trials','adjacent_slots')}
    def bounds(values):
        values = list(values)
        return [min(values),max(values)]
    stats.update(
        trials=len(selected['trials']), occupied_peak=max(r['buffered_requests_peak'] for r in rows),
        elapsed_ms=max(r['elapsed_ms'] for r in rows), success_range=bounds(r['successes'] for r in rows),
        http_503_range=bounds(r['statuses'].get('503',0) for r in rows),
        http_429_range=bounds(r['statuses'].get('429',0) for r in rows),
        transport_errors=sum(r['transport_errors'] for r in rows),
        confirmed_oom_trials=sum(bool(r['oom_pods']) for r in rows),
        confirmed_restarts=sum(r['restarts'] for r in rows),
        censored_trials=sum(bool(r['memory_censored']) for r in selected['trials']),
        all_oom_trials=sum(bool(r['oom_pods']) for r in selected['trials']),
        all_restarts=sum(r['restarts'] for r in selected['trials']),
        all_transport_errors=sum(r['transport_errors'] or 0 for r in selected['trials']),
        missing_transport_trials=sum(r['transport_errors'] is None for r in selected['trials']),
        initial_cohort=selected['trials'][0]['cohort_per_pod'], final_cohort=selected['cohort_per_pod'])
    for field in ('success_latency_ms', 'rejection_latency_ms'):
        stats[field] = {p: max((r[field][p] for r in rows if p in r[field]), default=None)
                        for p in ('p50','p95','p99')}
        stats['missing_'+field] = sum(not all(p in r[field] for p in ('p50','p95','p99')) for r in rows)
    if fixed is not None:
        body_hashes = {r['body_sha256'] for r in checkpoint['trials']}
        require(len(body_hashes) == 1, 'Comparison uses different payloads')
        stats.update(body_sha256=body_hashes.pop(),
                     verified_successes=sum(r['successes'] for r in rows),
                     http_503=sum(r['statuses'].get('503',0) for r in rows),
                     http_429=sum(r['statuses'].get('429',0) for r in rows))
    print(f"{size:>3} MiB: {len(selected['trials'])} trials, {len(rows)} confirmations, "
          f"{selected['slots']} slots, {selected['label']}", flush=True)
    return stats, meta, selected


def checked_bytes(path, data):
    require(not PG.search(data) and not SENSITIVE.search(data),
            f'Potential credential or sensitive payload in {path}. Inspect the private source before publication.')
    return data


def pack_raw(root, names, output):
    """Deterministic, path-safe tar of only explicitly selected artifact subtrees."""
    count = 0
    redactions = 0
    with output.open('xb') as dest, gzip.GzipFile(fileobj=dest, filename='', mode='wb', compresslevel=6,
                                                   mtime=0) as zipped, tarfile.open(fileobj=zipped, mode='w|') as tar:
        for name in names:
            base = root / name
            require(base.resolve() == root.resolve() / name and base.is_dir(), 'Raw artifacts must be local directories')
            for file in sorted(base.rglob('*')):
                rel = file.relative_to(root).as_posix()
                require(not file.is_symlink(), 'Unexpected symlink in raw evidence')
                if file.is_dir() or file.name == '.DS_Store' or file.name.startswith('._'):
                    continue
                require(file.is_file() and RAW_FILE.fullmatch(file.name) and 'kubeconfig' not in file.name.lower(),
                        f'Unexpected raw artifact in {name}')
                data, replaced = PG.subn(b'postgres://[REDACTED]@', file.read_bytes())
                redactions += replaced
                checked_bytes(rel, data)
                info = tarfile.TarInfo(name=rel)
                info.size = len(data)
                info.mode = 0o644
                tar.addfile(info, io.BytesIO(data))
                count += 1
    require(count and output.stat().st_size < 100 * 1024**2, 'Archive is empty or too big for the evidence repository')
    with tarfile.open(output, mode='r:gz') as check:
        members = check.getmembers()
        require(len(set(m.name for m in members)) == len(members) == count,
                'Archive contains unexpected or duplicate files')
    return dict(filename=output.name, files=count, redacted_database_authorities=redactions)


def combined_report(publication, version, prefix, runs, results):
    first = runs[0]
    combined = {k: first[k] for k in ('schema_version','status','stage','mode','repetitions','native_verified',
                                      'resources','errors','architecture','harness_commit','harness_dirty',
                                      'harness_sha256', *TIMES)}
    combined.update(run_id=f'v{version}-six-native-amd64-runs', started_at=min(r['started_at'] for r in runs),
                    finished_at=max(r['finished_at'] for r in runs), body_mib=list(SIZES), completed_sizes=list(SIZES),
                    per_size_provenance=runs)
    data = {'schema_version': 1, 'status':'completed', 'run':combined, 'sizes':results,
            'warnings': ['Each size used a separate host and image build. The audit requires an OOM in every trial '
                         'of a repeated adjacent setting to confirm a resource edge. The raw archive retains the '
                         'original labels and measurements.']}
    report.write_json(publication / 'run.json', combined)
    with patch.object(report, 'collect', return_value=data):
        report.generate(publication)
    font = base64.b64encode((REPO / "docs/assets/brand/fonts/Manrope-4.505.woff2").read_bytes()).decode()
    page = (publication/'report.html').read_text()
    page = page.replace('<style>', '<style>@font-face{font-family:Manrope;src:url(data:font/woff2;base64,'+font+
                        ') format("woff2");font-weight:200 800}body{--font-sans:Manrope,system-ui}',1)
    page = page.replace('a repeated adjacent setting with an observed OOM',
                        'at least three adjacent trials, each with an observed OOM, with no lower-slot resource failure')
    page = page.replace('Gateway body benchmark', f'Gateway v{version} body benchmark')
    for old, new in [('report.json','benchmarks.json'), ('trials.csv','trials.csv'), ('run.json','audit.json'),
                     ('provision.log','resource-evidence.tar.gz')]:
        require(f'href="{old}"' in page, 'Report link format changed')
        page = page.replace(f'href="{old}"', f'href="{prefix}-{new}"')
    page = page.replace('Run checkpoint</a>', 'Audit and provenance</a>').replace('Setup log</a>', 'Raw evidence</a>')
    (publication/f'{prefix}-benchmarks.html').write_text(page)
    (publication/'report.json').replace(publication/f'{prefix}-benchmarks.json')
    (publication/'trials.csv').replace(publication/f'{prefix}-trials.csv')
    (publication/'report.html').unlink()
    (publication/'run.json').unlink()
    require(material(publication, f'{prefix}-benchmarks.json') == data, 'Combined report does not match data')
    with (publication/f'{prefix}-trials.csv').open(newline='') as f:
        require(len(list(csv.DictReader(f))) == sum(len(s['trials']) for s in results), 'CSV missing trials')
    for href in re.findall(r'href="([^"]+)"', page):
        require((publication/href).is_file(), f'Broken HTML link {href}')


def produce(root, version, workflow_path, audit, results):
    prefix = f'gateway-{version}'
    runs = workflows(workflow_path, audit['runtime_commit'])
    for size,run in zip(SIZES,runs,strict=True):
        recorded_run(root,f'{size}mib',run['url'])
    supplementary = extras(root)
    if any(extra['kind']=='comparison' for extra in supplementary):
        audit['comparison'] = comparison(root,audit['runtime_commit'],supplementary)
    dest = root/'publication'
    with tempfile.TemporaryDirectory(dir=root,prefix='.staging-') as tmp:
        pub = Path(tmp)/'publication'
        pub.mkdir()
        audit['archive'] = pack_raw(root, [f'{s}mib' for s in SIZES], pub/f'{prefix}-resource-evidence.tar.gz')
        for extra in supplementary:
            if 'folder' in extra:
                sub = extra['folder']
                extra['archive'] = pack_raw(root, ['extras/'+sub], pub/f'{prefix}-extra-{sub}.tar.gz')
        audit['supplemental_runs'] = supplementary
        if 'comparison' in audit:
            comparison_files(root,pub,prefix,audit['comparison'])
        if supplementary:
            report.write_json(pub/f'{prefix}-extras.json', [{k:v for k,v in e.items() if k != 'archive'} for e in supplementary])
        report.write_json(pub/f'{prefix}-audit.json', audit)
        report.write_json(pub/f'{prefix}-workflows.json', runs)
        (pub/f'{prefix}-audit.py').write_bytes(Path(__file__).read_bytes())
        (pub/'Manrope-OFL.txt').write_bytes((REPO/'docs/assets/brand/fonts/Manrope-OFL.txt').read_bytes())
        combined_report(pub,version,prefix,audit['provenance'],results)
        redactions = audit['archive']['redacted_database_authorities']
        extra_note = ('The additional workflow files describe separate runs excluded from the six searches. '
                      'Extract their archives separately and copy the extras JSON as extras.json next to the script.\n'
                      if supplementary else '')
        if 'comparison' in audit:
            extra_note += ('Copy the baseline manifest as baseline-manifest.json alongside extras.json. '
                           'Run with --comparison-only and the same --commit to check the three trials of each version.\n')
        (pub/'README.md').write_text(f"""# Gateway v{version} benchmark evidence

Six adaptive searches on native amd64 measured Gateway and harness commit
\x60{audit['runtime_commit']}\x60. The {audit['trials']} trials used two fresh Gateway pods
per trial with 2 CPUs, 1 GiB of memory and a 512 MiB serialized-body budget per pod.

Open \x60{prefix}-benchmarks.html\x60 to explore the results. Keep the files
together for working links to JSON, CSV, the audit, and raw evidence.
The main archive includes {audit['archive']['files']} files with all trial results, checkpoints,
failed resource trials, pod observations and setup logs. The packager
removed credentials from {redactions} database URL entries in synthetic benchmark snapshots.
It preserved the measurement fields.

Verify these files with \x60shasum -a 256 -c {prefix}-evidence-SHA256SUMS\x60.
To reanalyze the raw data, extract the main archive beside this script.
{extra_note}From the measured Gateway source checkout, run the following command
with Python 3.11 or later, setting EVIDENCE to this directory.

\x60\x60\x60sh
python3 "$EVIDENCE/{prefix}-audit.py" --audit-only \\
  --commit {audit['runtime_commit']}
\x60\x60\x60
""")
        checks = []
        for path in sorted(pub.iterdir()):
            data = path.read_bytes()
            if not path.name.endswith(('.tar.gz', '.py')):
                checked_bytes(path.name, data)
            checks.append(f'{sha(data)}  {path.name}\n')
        manifest = f'{prefix}-evidence-SHA256SUMS'
        (pub/manifest).write_text(''.join(checks))
        subprocess.run(['shasum','-a','256','-c',manifest],cwd=pub,check=True,stdout=subprocess.DEVNULL)
        if dest.exists():
            require((dest/manifest).read_bytes() == (pub/manifest).read_bytes(),
                    'Different publication already exists. Retain it separately before regenerating.')
            subtree = {p.name for p in dest.iterdir() if p.name != '.DS_Store'}
            require(subtree == {p.name for p in pub.iterdir()},'Unexpected publication contents')
            subprocess.run(['shasum','-a','256','-c',manifest],cwd=dest,check=True,stdout=subprocess.DEVNULL)
        else:
            pub.replace(dest)
    return dest


def read_archive(archive, version):
    require(re.fullmatch('[a-f0-9]{40}', archive), 'Provide a full evidence archive SHA')
    prefix = f'gateway-{version}'
    def blob(name):
        return git('show',f'{archive}:{name}')
    lines = blob(f'{prefix}-evidence-SHA256SUMS').decode().splitlines()
    hashes = dict()
    for line in lines:
        entry = re.fullmatch(r'([a-f0-9]{64})  ([\w.-]+)',line)
        require(entry is not None, 'Malformed checksum in pinned archive')
        digest, name = entry.groups()
        require(name not in hashes, 'Duplicate filename')
        hashes[name] = digest
    def verified(name):
        value = blob(name)
        require(sha(value) == hashes[name], f'Checksum mismatch for archived {name}')
        return value
    return hashes,verified


def verify_publication(root, version, archive):
    pub = root/'publication'
    prefix = f'gateway-{version}'
    manifest = f'{prefix}-evidence-SHA256SUMS'
    if archive:
        hashes, read = read_archive(archive,version)
        require((pub/manifest).read_bytes() == git('show',f'{archive}:{manifest}'),
                'Archive manifest differs from local evidence')
        for name in hashes:
            require(read(name) == (pub/name).read_bytes(), f'Archived {name} differs from local evidence')
    subprocess.run(['shasum','-a','256','-c',manifest],cwd=pub,check=True,stdout=subprocess.DEVNULL)
    audit = material(pub,f'{prefix}-audit.json')
    POLICY['validate_report'](audit)
    return audit



def comparison(root,commit,items):
    arms = [e for e in items if e['kind']=='comparison']
    require(len(arms)==2 and len({e['url'] for e in arms})==1,
            'Same-runner comparison requires exactly two artifacts from one workflow')
    folders = {e['folder'] for e in arms}
    require(folders == {f'comparison-{VERSION}',f'comparison-{PREVIOUS}'},'Unexpected comparison directories')
    manifest = (root/'baseline-manifest.json').read_bytes()
    require(BASELINE.endswith('@sha256:'+sha(manifest)),'Baseline manifest does not match the release digest')
    baseline_config = json.loads(manifest)['config']['digest']
    hashes = source(commit,VERSION,False)
    variants = {}
    for title,version,expected in (('candidate',VERSION,dict(source_commit=commit)),
                                  ('baseline',PREVIOUS,dict(source_commit=BASELINE_COMMIT, reference=BASELINE,
                                                           version=PREVIOUS, id=baseline_config))):
        path = root/'extras'/f'comparison-{version}'
        stats,run,setting = audit_one(path,5,commit,hashes,expected)
        variants[title] = dict(version=version, run=run, stats=stats, trials=setting['trials'])
    first, second = variants['candidate'], variants['baseline']
    require(first['run']['preflight']==second['run']['preflight'],'Comparison host, Docker or toolchain changed')
    require(first['run']['finished_at'] <= second['run']['started_at'], 'Comparison run order differs')
    require(first['stats']['body_sha256']==second['stats']['body_sha256'],'Comparison bodies differ')
    return dict(workflow=arms[0]['url'], variants=variants,
                method='One native amd64 host. The candidate ran first, followed by the immutable baseline, '
                       'with three fresh-pod trials per variant, 5 MiB JSON, eight slots per pod and 16 offered per pod. '
                       'The same harness and payload hashes, resource limits and mock delays were verified.',
                limitation='Success timings include 12 seconds of mock delays. The comparison has three trials per version '
                           'and does not isolate Gateway overhead or establish a production latency guarantee.')


def comparison_files(root, publication, prefix, result):
    report.write_json(publication/f'{prefix}-comparison-audit.json',result)
    (publication/f'{prefix}-baseline-manifest.json').write_bytes((root/'baseline-manifest.json').read_bytes())
    font = base64.b64encode((REPO / "docs/assets/brand/fonts/Manrope-4.505.woff2").read_bytes()).decode()
    for variant,data in result['variants'].items():
        name=f'{prefix}-{variant}-latency'
        version = data['version']
        folder = root / 'extras' / f'comparison-{version}'
        with tempfile.TemporaryDirectory(dir=root,prefix='.comparison-') as tmp:
            staging = Path(tmp)
            original = material(folder,'report.json')
            report.write_json(staging/'run.json',original['run'])
            with patch.object(report, 'collect', return_value=original):
                report.generate(staging)
            (staging/'trials.csv').replace(publication/f'{name}.csv')
            (staging/'report.json').replace(publication/f'{name}.json')
            page=(staging/'report.html').read_text()
        page=page.replace('<style>', '<style>@font-face{font-family:Manrope;src:url(data:font/woff2;base64,'+font+
                          ') format("woff2");font-weight:200 800}body{--font-sans:Manrope,system-ui}',1)
        page=page.replace('Gateway body benchmark',f'Gateway v{version} · same-runner latency')
        page=page.replace('href="report.json"',f'href="{name}.json"').replace('href="trials.csv"',f'href="{name}.csv"')
        page=page.replace('href="run.json"',f'href="{prefix}-comparison-audit.json"').replace(
            'Run checkpoint</a>', 'Comparison audit</a>')
        page=page.replace('href="provision.log"',f'href="{prefix}-extra-comparison-{version}.tar.gz"').replace(
            'Setup log</a>', 'Raw evidence</a>')
        for href in re.findall(r'href="([^"]+)"',page):
            require((publication/href).is_file(),f'Broken comparison report link {href}')
        (publication/f'{name}.html').write_text(page)


def paired_doc(audit,base):
    if 'comparison' not in audit:
        return ''
    paired=audit['comparison']
    variants=paired['variants']
    host=variants['candidate']['run']
    docker=host['preflight']['docker']
    result=[]
    for v in variants.values():
        s=v['stats']
        result.append(f"| v{v['version']} | {s['verified_successes']} / {s['http_503']} / {s['http_429']} | "
                      f"{timing(s['success_latency_ms'])} | {timing(s['rejection_latency_ms'])} | "
                      f"{seconds(s['elapsed_ms'])} | {s['rss_peak_mib']:.2f} / {s['cgroup_peak_mib']:.2f} | "
                      f"{s['transport_errors']} / {s['confirmed_oom_trials']} / {s['confirmed_restarts']} |")
    rows='\n'.join(result)
    first=variants['candidate']['stats']
    second=variants['baseline']['stats']
    if None in (first['success_latency_ms']['p95'], second['success_latency_ms']['p95']):
        delta_text = 'unavailable because a successful response was missing'
    else:
        delta = first['success_latency_ms']['p95']-second['success_latency_ms']['p95']
        delta_text = f'{delta:+.1f} ms'
    rss=first['rss_peak_mib']-second['rss_peak_mib']
    cg=first['cgroup_peak_mib']-second['cgroup_peak_mib']
    return f"""
## Same-runner latency and memory comparison

The [comparison workflow]({paired['workflow']}) used one native amd64
{model(host)} host with {docker['NCPU']} Docker CPUs and {docker['MemTotal']:,}
bytes of Docker memory. It ran the candidate followed by v{PREVIOUS} at
\x60{BASELINE}\x60. The harness, 5 MiB body hash, mock delays and pod limits
matched. Each version ran three fresh-pod trials with eight slots and
16 offered requests per pod. These trials are separate from the adaptive
searches above.

| Version | Verified / 503 / 429 totals | Success p50 / p95 / p99 s | Rejection p50 / p95 / p99 s | Longest batch s | RSS / cgroup peak MiB | Transport errors / OOM trials / restarts |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
{rows}

Relative to v{PREVIOUS}, the differences for the candidate were
**{delta_text}** for worst per-trial success p95, **{rss:+.2f} MiB**
for peak RSS and **{cg:+.2f} MiB** for peak cgroup memory.
The timing columns show the largest
per-trial values. Success timings include 12 seconds of mock delay.
Three trials per version give limited precision for attributing latency
or memory differences to the runtime.

[Candidate report]({base}-candidate-latency.html) · [Baseline report]({base}-baseline-latency.html) · [Comparison audit]({base}-comparison-audit.json) · [Baseline manifest]({base}-baseline-manifest.json)
"""


def span(values):
    a,b = values
    return str(a) if a == b else f'{a}–{b}'


def seconds(ms):
    return '—' if ms is None else f'{ms/1000:.3f}'


def timing(values):
    return ' / '.join(seconds(values[p]) for p in ('p50','p95','p99'))


def model(run):
    return (run['preflight']['host'].get('cpu_model') or 'Unavailable').replace('|',r'\|')


def render(root,version,archive,compare):
    pub = root/'publication'
    prefix = f'gateway-{version}'
    audit = material(pub,f'{prefix}-audit.json')
    actions = workflows(pub/f'{prefix}-workflows.json',audit['runtime_commit'])
    stats, provenance = audit['sizes'], audit['provenance']
    commit = audit['runtime_commit']
    base = f'{SITE}/v{version}/{prefix}'
    def total(field):
        return sum(s[field] for s in stats)
    def lines(values):
        return '\n'.join(values)
    hosts, memory, timing_rows = [], [], []
    for s,run,wf in zip(stats,provenance,actions,strict=True):
        size = s['body_mib']
        docker = run['preflight']['docker']
        utc = run['started_at'][:19].replace('T', ' ')
        hosts.append(f"| {size} | {utc} | {model(run)} | {docker['NCPU']} / {docker['MemTotal']} | "
                     f"{s['initial_cohort']} → {s['final_cohort']} | {s['trials']} | "
                     f"[Run {wf['databaseId']}]({wf['url']}) · \x60{run['image']['id']}\x60 |")
        adjacent = (f"{s['adjacent_slots']}, {s['adjacent_oom_trials']}/{s['adjacent_trials']}"
                    if s['adjacent_slots'] else '—')
        memory.append(f"| {size} | {s['slots']} | {s['stable_trials']} / {s['http_clean_trials']} | "
                      f"{s['occupied_peak']} | {adjacent} | {s['rss_peak_mib']:.2f} / {s['cgroup_peak_mib']:.2f} | "
                      f"{s['headroom_mib']:.2f} | {s['label']} |")
        timing_rows.append(f"| {size} | {timing(s['success_latency_ms'])} | {timing(s['rejection_latency_ms'])} | "
                           f"{seconds(s['elapsed_ms'])} | {span(s['success_range'])} | {span(s['http_503_range'])} | "
                           f"{span(s['http_429_range'])} | {s['transport_errors']} / "
                           f"{s['confirmed_oom_trials']} / {s['confirmed_restarts']} |")
    incomplete = total('missing_transport_trials')
    missing = total('missing_success_latency_ms') + total('missing_rejection_latency_ms')
    notes = []
    if incomplete:
        notes.append(f"Transport totals exclude {incomplete} trials with unavailable client counts.")
    if missing:
        notes.append("Some confirmation latency distributions are incomplete. The table shows the highest "
                     "available per-trial percentile and uses a dash where no sample was available.")
    if total('transport_errors'):
        notes.append("In resource-stable trials, lost denial responses reconcile with server admission counters. "
                     "These transport errors exclude the affected trials from the HTTP-clean count.")
    else:
        notes.append("All confirmations completed without client transport errors.")
    lead = f"""# v{version} release benchmark

Six native amd64 adaptive searches completed **{audit['trials']} fresh-pod trials**.
Each payload size had at least three resource-stable confirmations at its
selected setting.

## Runtime and method

The Gateway runtime and benchmark harness used source commit
[\x60{commit[:12]}\x60]({GITHUB}/commit/{commit}).
Each GitHub-hosted runner built the production Dockerfile from that commit.
Host, Docker engine, runtime image and kind node architectures matched. Each
trial used two fresh Gateway pods with **2 CPUs**, **1 GiB** of memory and a
**512 MiB** serialized-body budget per pod.

The driver offered exact-sized JSON over HTTP/1.1 directly to both pods.
The mock paused reads for 10 seconds and waited two seconds after upload.
The driver checked the body size, hash and credential stripping. PostgreSQL
and Redis backed the Gateway. Client, condition and trial deadlines were
180, 300 and 600 seconds. Upload waiting was disabled.

Each workflow ran one adaptive search. The equivalent local command for each
size uses a separate output directory.

\x60\x60\x60bash
scripts/bench-body-admission --json run --build --body-mib <size> \\
  --repetitions 3 --output target/release-benchmarks/v{version}/<size>mib
\x60\x60\x60

| JSON MiB | UTC start | Host CPU | Docker CPUs / RAM bytes | Offered per pod, initial → final | Trials | Workflow and runtime image ID |
| ---: | --- | --- | ---: | ---: | ---: | --- |
{lines(hosts)}

## Memory and capacity

The audit replayed the measurements from the raw evidence, checked source
hashes and resource caps, reconciled admissions for stable trials and
verified two distinct, fresh pods per trial. RSS and cgroup peaks are the
highest per-pod observations across confirmations. Headroom subtracts peak
cgroup memory from 1,024 MiB.

| MiB | Slots / pod | Stable / HTTP-clean | Peak active | Adjacent slots, OOM trials | RSS / cgroup peak MiB | Headroom MiB | Result |
| ---: | ---: | ---: | ---: | ---: | ---: | ---: | --- |
{lines(memory)}

The release audit requires at least three stable confirmations and at least
three trials at the next slot count, each with an out-of-memory event (OOM),
to report a confirmed resource edge. Any lower-slot resource failure in the
same cohort rules out that label. Other complete searches give tested lower
bounds. A dash in the adjacent column means that setting was untested.
Source and authentication limits can keep slots idle. Use peak active slots
to judge occupancy and allow additional memory headroom in production.

## Timing and outcomes

Latency columns give the highest observed per-trial p50, p95 and p99 at
the selected setting. Elapsed time is the longest confirmation. Ranges
cover counts across both pods per confirmation. The last column totals
events across all confirmations. Rejection latency covers HTTP 429 and
503 responses.

| MiB | Success p50 / p95 / p99 s | Rejection p50 / p95 / p99 s | Elapsed s | Verified | HTTP 503 | HTTP 429 | Transport errors / OOM trials / restarts |
| ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
{lines(timing_rows)}

{lines(notes)}

Across the **full search**, {total('all_oom_trials'):,} trials encountered OOMs.
Gateway recorded {total('all_restarts'):,} restarts and the driver recorded
{total('all_transport_errors'):,} transport errors. Memory peaks were censored in
{total('censored_trials'):,} trials. The raw archive retains these observations,
including failed trials and the original per-size reports.
"""
    comparison = ''
    if compare:
        _, read = read_archive(PREV_ARCHIVE,PREVIOUS)
        prior = json.loads(read(f'gateway-{PREVIOUS}-audit.json'))
        peers = {s['body_mib']:(s,r) for s,r in zip(prior['sizes'],prior['provenance'],strict=True)}
        differences = []
        for s,r in zip(stats,provenance,strict=True):
            old,old_run = peers[s['body_mib']]
            same = (old_run['architecture'] == r['architecture'] and old_run['resources'] == r['resources']
                    and old_run['harness_sha256'] == r['harness_sha256'] and old['final_cohort'] == s['final_cohort'])
            if not same:
                differences.append(f"| {s['body_mib']} | Method or cohort changed | — | — | — | — |")
                continue
            cpu = 'Same CPU model' if model(old_run)==model(r) and model(r)!='Unavailable' else 'CPU model varies or unavailable'
            if any(r['preflight']['docker'][k]!=old_run['preflight']['docker'][k] for k in ('NCPU','MemTotal')):
                cpu += ', Docker limits differ'
            differences.append(f"| {s['body_mib']} | {cpu} | {old['slots']} → {s['slots']} | "
                               f"{old['occupied_peak']} → {s['occupied_peak']} | "
                               f"{old['cgroup_peak_mib']:.2f} → {s['cgroup_peak_mib']:.2f} | "
                               f"{seconds(old['success_latency_ms']['p95'])} → {seconds(s['success_latency_ms']['p95'])} |")
        comparison = f"""
## Comparison with v{PREVIOUS}

Arrows run from [v{PREVIOUS}](v{PREVIOUS}.md) to v{version}. The table compares
only matching architectures, pod limits, harness hashes and final offered
cohorts. Each search selected its own slot count. The runners were
independent, even when they shared a CPU model.

| MiB | Runner comparison | Configured slots / pod | Peak active | Peak cgroup MiB | Worst confirmation success p95 s |
| ---: | --- | ---: | ---: | ---: | ---: |
{lines(differences)}

The success latency includes the mock service's 12 seconds of deliberate
delay. Changes in authentication and admission timing can alter the number
of requests competing for memory. Different occupancy, hardware and
selected settings also affect observed peaks and latency. Use a controlled comparison
on the same runner at a fixed setting to assess runtime changes.
"""
    extra_lines = []
    for extra in audit['supplemental_runs']:
        text = f"- [{extra['kind'].capitalize()} run]({extra['url']})"
        if extra.get('archive'):
            text += f" · [Raw evidence]({SITE}/v{version}/{extra['archive']['filename']})"
        else:
            text += ' · No artifact was produced.'
        extra_lines.append(text+' — '+extra['note'])
    extra_section = ""
    if extra_lines:
        extra_section = """
## Additional runs

Each archive below retains original setup, trial and failure evidence separately from the six adaptive searches.

""" + lines(extra_lines) + '\n'
    links=f"""
## Evidence

[Interactive report]({base}-benchmarks.html) · [Report JSON]({base}-benchmarks.json) · [Trial CSV]({base}-trials.csv) · [Per-size provenance and audit]({base}-audit.json)

[Raw trials, setup, and checkpoints]({base}-resource-evidence.tar.gz) · [Checksums]({base}-evidence-SHA256SUMS) · [Workflow records]({base}-workflows.json)

[Immutable evidence archive]({GITHUB}/tree/{archive}).
"""
    doc = lead + comparison + paired_doc(audit,base) + extra_section + links
    if archive!='ARCHIVE_SHA_PENDING':
        require(POLICY['ARCHIVE_LINK'].findall(doc)==[archive], 'Unexpected archive link in Markdown')
    url_targets = re.findall(re.escape(f'{SITE}/v{version}/')+r'([\w.-]+)',doc)
    require(url_targets and all((pub/name).is_file() for name in url_targets), 'Missing public evidence file')
    suffix = '.draft.md' if archive=='ARCHIVE_SHA_PENDING' else '.md'
    (root/f'v{version}{suffix}').write_text(doc)


def stage_previous(root):
    # A dry run must use its real previous version in its own directory.
    hashes, read = read_archive(PREV_ARCHIVE, PREVIOUS)
    prefix = f'gateway-{PREVIOUS}'
    previous = json.loads(read(prefix+'-audit.json'))
    raw = read(prefix+'-resource-evidence.tar.gz')
    with tarfile.open(fileobj=io.BytesIO(raw),mode='r:gz') as tar:
        tar.extractall(root,filter='data')
    (root/'workflows.json').write_bytes(read(prefix+'-workflows.json'))
    return previous


def analyze(root,commit,version,test=False,sizes=SIZES):
    hashes = source(commit,version,test)
    rows = [audit_one(root, size, commit, hashes) for size in sizes]
    stats, provenance, results = map(list,zip(*rows))
    audit = dict(runtime_commit=commit, trials=sum(s['trials'] for s in stats), sizes=stats, provenance=provenance,
                 method='Reanalyze original trials with the benchmark harness. Verify source hashes, caps, native '
                        'architecture, body integrity, request reconciliation and fresh pods. Require at least three '
                        'stable trials and an OOM in every trial of the repeated adjacent setting for a resource edge, '
                        'with no lower-slot resource failure at the same cohort. Otherwise report a tested lower bound.')
    if tuple(sizes) == SIZES:
        require(POLICY['validate_report'](audit) == commit, 'Source mismatch')
    return audit,results


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--commit', help='Full SHA of the measured runtime and harness, defaults to runtime-sha.txt')
    parser.add_argument('--workflows', type=Path, default=HERE/'workflows.json', help='Successful workflow records')
    parser.add_argument('--size', type=int, choices=SIZES, help='Audit a single downloaded size only')
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument('--archive', help='Verify pinned archive commit against publication/ and write v1.9.0.md')
    mode.add_argument('--audit-only',action='store_true',help='Audit raw evidence without assembling a publication')
    mode.add_argument('--comparison-only',action='store_true', help='Verify a downloaded comparison pair and print the results')
    mode.add_argument('--self-test-v180', action='store_true', help='Replay the archived v1.8.0 run in an isolated directory')
    args = parser.parse_args()
    if args.self_test_v180:
        require(not args.commit and not args.size, 'Separate dry run must use archived inputs only')
        root = Path(tempfile.mkdtemp(dir=HERE,prefix='self-test-v1.8.0-'))
        print(f'Isolated v1.8.0 self-test in {root}',flush=True)
        previous = stage_previous(root)
        commit = previous['runtime_commit']
        audit, results = analyze(root,commit,PREVIOUS,True)
        for new,old in zip(audit['sizes'],previous['sizes'],strict=True):
            matches(new,old,'Historical measurement')
        require(audit['trials']==previous['trials'],'Historical trial count differs')
        produce(root,PREVIOUS,root/'workflows.json',audit,results)
        verify_publication(root,PREVIOUS,None)
        render(root,PREVIOUS,PREV_ARCHIVE,False)
        print(f'Historical self-test passed for {audit["trials"]} trials. No v{VERSION} results generated.')
        return
    commit = args.commit or (HERE/'runtime-sha.txt').read_text().strip()
    if args.comparison_only:
        values = extras(HERE)
        result = comparison(HERE,commit,values)
        print(paired_doc(dict(comparison=result),f'{SITE}/v{VERSION}/gateway-{VERSION}'))
        return
    if args.archive:
        require(not args.size, 'Archive verification requires all sizes')
        source(commit, VERSION, False)
        audit = verify_publication(HERE,VERSION,args.archive)
        require(commit == audit['runtime_commit'],'Different measured commit in archive')
        render(HERE,VERSION,args.archive,True)
        print(f'Pinned benchmark page verified at {HERE}/v{VERSION}.md')
        return
    audit,results = analyze(HERE,commit,VERSION,sizes=[args.size] if args.size else SIZES)
    if args.audit_only or args.size:
        print(f'Audited {audit["trials"]} trials. No files written.')
        return
    produce(HERE,VERSION,args.workflows,audit,results)
    verify_publication(HERE,VERSION,None)
    report.write_json(HERE/'summary.json',dict(runtime_commit=commit,trials=audit['trials'],sizes=audit['sizes']))
    render(HERE,VERSION,'ARCHIVE_SHA_PENDING',True)
    print(f'Checked publication/ and generated v{VERSION}.draft.md for {audit["trials"]} trials. '
          'Use --archive <40-char evidence SHA> to verify the checked-in archive and generate the final page.')


if __name__ == '__main__':
    main()

