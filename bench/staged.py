"""Run reproducible proposal searches in waves. Read reference moves only for scoring."""
import argparse
import concurrent.futures
import csv
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
import threading
import time
from collections import Counter

from works import APP


def attempt(binary, sfen, ms, nodes, eager, tt_mb, refine_ms, shorten_ms=0, exact_ms=0):
    cmd = [binary, sfen, '--proposal-only', '--auto-nodes', '--proof-first',
           '--nodes', str(nodes), '--ms', str(ms)]
    if eager:
        cmd.append('--eager')
    if shorten_ms:
        cmd.extend(['--shorten-ms', str(shorten_ms)])
    if refine_ms:
        cmd.extend(['--refine-ms', str(refine_ms)])
    if exact_ms:
        cmd.extend(['--exact-ms', str(exact_ms)])
    started = time.monotonic()
    proc = subprocess.run(cmd, capture_output=True, text=True, timeout=(3 * (ms + exact_ms) + refine_ms + 2 * shorten_ms) / 1000 + 15,
                          env=dict(os.environ, RT_TT_MB=str(tt_mb)))
    elapsed = round(1000 * (time.monotonic() - started))
    if proc.returncode:
        raise RuntimeError(f'{proc.returncode}: {proc.stderr[:500]}')
    fields = dict(re.findall(r'\b(\w+)=([^\s]+)', proc.stdout))
    moves = re.search(r' pv=(.+)', proc.stdout)
    pv = moves[1].split() if moves else []
    if len(pv) != int(fields.get('plies', 0)) or bool(pv) != (fields['proposal'] != 'Unknown'):
        raise ValueError('inconsistent proposal')
    extra = dict(exact_ms=exact_ms, rule_length=fields['rule_length'], rule_state=fields['rule_state'],
                 rule_nodes=int(fields['rule_nodes']), line=fields['line'],
                 line_length_relation=fields.get('line_length_relation', 'Unknown'),
                 **{k: int(fields[k]) if fields.get(k, '-') != '-' else None
                    for k in ('assumed_ms', 'sure_ms', 'least_ms')}) if 'rule' in fields else {}
    return dict(extra, shorten_ms=shorten_ms, shortened=fields.get('shortened'),
                previous_upper=fields.get('previous_upper'), refine_ms=refine_ms, refinement=fields.get('refinement'), ms=ms, nodes=nodes, eager=eager, tt_mb=tt_mb, wall_ms=elapsed,
                stage=fields['proposal_stage'], reason=fields['proposal_reason'],
                work=int(fields['proposal_work']), search_ms=int(fields['proposal_search_ms']),
                search=fields['proposal_search'], proof=fields['proposal_proof'],
                verify=fields['proposal_verify'], replay=fields['proposal_replay'],
                tt_hits=fields.get('proposal_tt_hits'), tt_misses=fields.get('proposal_tt_misses'),
                tt_replacements=fields.get('proposal_tt_replacements'),
                strict=fields['strict_dfpn'], proposal=fields['proposal'], pv=pv)


def summarize(history):
    """Rows are grouped by wave, each id has at most one success."""
    waves = []
    acquired = set()
    for ms in sorted({r['ms'] for r in history}):
        rows = [r for r in history if r['ms'] == ms]
        found = [r for r in rows if r['pv']]
        before = len(acquired)
        acquired.update(r['id'] for r in found)
        failures = Counter(r['stage'] + '/' + r['reason'] for r in rows if not r['pv'])
        waves.append(dict(ms=ms, attempted=len(rows), new=len(acquired)-before,
                          total=len(acquired), exact=sum(r['exact'] for r in found),
                          surplus=sum(r['proposal'] == 'Surplus' for r in found),
                          failures=failures))
    return waves


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('inputs', type=Path, help='JSON object mapping id to [SFEN, USI move list]')
    parser.add_argument('out', type=Path)
    parser.add_argument('--binary', type=Path, default=APP/'target/release/ayazume')
    parser.add_argument('--workers', type=int, default=2)
    parser.add_argument('--ms', type=int, nargs='+', default=[12000, 60000, 300000])
    parser.add_argument('--nodes', type=int, default=2000000)
    parser.add_argument('--tt-mb', type=int, default=64)
    parser.add_argument('--eager', action='store_true')
    parser.add_argument('--only', nargs='+')
    parser.add_argument('--shorten-ms', type=int, default=0, help='extra time to tighten proof bounds')
    parser.add_argument('--refine-ms', type=int, default=0, help='extra time for surplus reduction')
    parser.add_argument('--exact-ms', type=int, default=0, help='extra time to settle the length under MidV3')
    parser.add_argument('--diversify', action='store_true',
                        help='double TT up to 4x and alternate interposition order on retries')
    parser.add_argument('--retry-limit', type=int, help='retry at most N unresolved ids per wave')
    args = parser.parse_args()
    if min(args.shorten_ms, args.refine_ms, args.exact_ms) < 0:
        parser.error('shortening, refinement and exact budgets cannot be negative')
    if args.retry_limit is not None and args.retry_limit < 1:
        parser.error('retry limit must be positive')
    if min(args.workers, args.nodes, args.tt_mb, *args.ms) < 1 or args.ms != sorted(set(args.ms)):
        parser.error('positive budgets and strictly increasing deadlines required')
    inputs = json.loads(args.inputs.read_text())
    keys = sorted(set(args.only or inputs))
    args.out.mkdir(exist_ok=True, parents=True)
    version = hashlib.sha256(args.binary.read_bytes()).hexdigest()

    def measure(key, ms, tt_mb, eager):
        sfen = inputs[key][0]
        signature = [version, sfen, ms, args.nodes, tt_mb, eager, args.workers]
        if args.refine_ms:
            signature.append(args.refine_ms)
        if args.shorten_ms:
            signature.append({'shorten_ms': args.shorten_ms})
        if args.exact_ms:
            signature.append({'exact_ms': args.exact_ms})
        name = hashlib.sha256(json.dumps(signature).encode()).hexdigest()
        path = args.out / (name + '.json')
        if path.exists():
            result = json.loads(path.read_text())
        else:
            result = attempt(args.binary, sfen, ms, args.nodes, eager, tt_mb, args.refine_ms, args.shorten_ms,
                             *([args.exact_ms] if args.exact_ms else []))
            result.update(sfen=sfen, binary=version, workers=args.workers)
            tmp = path.with_suffix(f'.{threading.get_ident()}.tmp')
            tmp.write_text(json.dumps(result))
            tmp.replace(path)
        return dict(result, id=key)

    history = []
    with concurrent.futures.ThreadPoolExecutor(args.workers) as pool:
        for i, ms in enumerate(args.ms):
            factor = min(i, 2) if args.diversify else 0
            tt_mb = args.tt_mb << factor
            eager = args.eager ^ (args.diversify and i % 2 == 1)
            if not keys:
                break
            # Only this wave is capped. Unattempted ids remain eligible.
            limit = args.retry_limit if i and args.retry_limit else len(keys)
            selected, deferred = keys[:limit], keys[limit:]
            current = []
            for future in concurrent.futures.as_completed([pool.submit(measure, k, ms, tt_mb, eager) for k in selected]):
                row = future.result()
                row['exact'] = bool(row['pv']) and row['pv'] == inputs[row['id']][1]
                current.append(row)
                print(ms, len(current), row['id'], row['stage'], row['reason'], flush=True)
            history.extend(sorted(current, key=lambda r: r['id']))
            keys = sorted(r['id'] for r in current if not r['pv'] and r['search'] != 'NoMate')
            keys.extend(deferred)
            print(ms, Counter((r['stage'], r['reason']) for r in current), flush=True)
            (args.out/'summary.json').write_text(json.dumps(summarize(history), indent=2) + '\n')
            with (args.out/'attempts.csv').open('w', newline='') as f:
                writer = csv.DictWriter(f, fieldnames=list(dict.fromkeys(k for r in history for k in r)))
                writer.writeheader()
                for row in history:
                    writer.writerow(dict(row, pv=' '.join(row['pv'])))


if __name__ == '__main__':
    main()
