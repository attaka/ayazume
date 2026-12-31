"""Replay staged candidates, then compare returned PVs with held-out moves."""
import argparse
import csv
import json
import re
import subprocess
from collections import Counter
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

from works import APP


def candidates(paths, refs):
    chosen = {}
    for path in paths:
        with path.open(newline='') as f:
            for row in csv.DictReader(f):
                key = row['id']
                if row['sfen'] != refs[key][0]:
                    raise ValueError(f'{key}: position changed')
                # Remember misses, but never discard an earlier usable candidate.
                if row['pv'].strip() or key not in chosen:
                    chosen[key] = row
    return chosen


def first_difference(left, right):
    return next((i for i, (a, b) in enumerate(zip(left, right)) if a != b), None)


def score(output, pv, ref):
    header = re.search(r'^pvs=(Complete|Incomplete) target_plies=(\d+) count=(\d+) (?:twins=(\d+) )?',
                       output, re.M)
    count = len(set(re.findall(r'^pvs-line (.+)$', output, re.M)))
    twins = set(re.findall(r'^pvs-twin (.+)$', output, re.M))
    # The reference may take another of the equal attacks in a variation.
    lines = twins.union(re.findall(r'^pvs-line (.+)$', output, re.M))
    if (not header or int(header[2]) != len(pv) or count != int(header[3])
            or len(twins) != int(header[4] or 0) or len(lines) != count + len(twins)
            or any(len(line.split()) != len(pv) for line in lines)):
        raise ValueError('inconsistent PV enumeration')
    for line in sorted(lines):
        divergence = first_difference(pv, line.split())
        if divergence is not None and divergence % 2 == 0:
            raise ValueError(f'PV first differs on attacker ply {divergence + 1}: {line}')
    forks = re.findall(r'^unresolved-fork ply=(\d+) reply=(\S+) stage=(\w+) total_limit=(\d+)$',
                       output, re.M)
    unresolved = int(re.search(r'\bunresolved_forks=(\d+)', output)[1])
    if len(forks) != unresolved or (header[1] == 'Complete') != (unresolved == 0):
        raise ValueError('inconsistent fork diagnostics or outdated binary')
    # Lines that leave the seed by another check of equal length. Only the
    # exact search looks for them, and tells whether it is through.
    attack = re.search(r'^target_state=(\w+) others=(\d+) open_checks=(\d+) others_state=(\w+)$',
                       output, re.M)
    others = set(re.findall(r'^pvs-other (.+)$', output, re.M))
    pending = set(re.findall(r'^pending-line (.+)$', output, re.M))
    if len(others) != int(attack[2] if attack else 0) or others & lines or pending & lines:
        raise ValueError('inconsistent lines beside the seed')
    if attack and (attack[4] == 'Complete') != (attack[3] == '0'):
        raise ValueError('inconsistent state of the other checks')
    overruns = re.findall(r'^overrun-fork ply=(\d+) reply=(\S+) result=(\w+) nodes=\d+$',
                          output, re.M)
    longer = {(ply, reply): kind for ply, reply, kind in re.findall(
        r'^longer-fork ply=(\d+) reply=(\S+) (over=\w+(?: surplus=\w+)?)', output, re.M)}
    kinds = [longer.get((i, m), '') for i, m, result in overruns if result == 'Outlasts']
    # Two plies longer, but only with a piece left over. A block that is
    # futile beside such a variation does not count on its own.
    spare = 'over=2 surplus=Forced'
    if any(kind not in (spare, 'over=Futile') for kind in kinds) or kinds and spare not in kinds:
        status = 'Outlasted'
    elif any(result == 'Unknown' for _, _, result in overruns):
        status = 'Undecided'
    elif kinds:
        status = 'LongerWithSurplus'
    elif ' '.join(ref) in lines:
        status = 'Included'
    elif ' '.join(ref) in others:
        status = 'OtherAttack'
    elif ' '.join(ref) in pending:
        status = 'Pending'
    elif len(pv) != len(ref):
        status = 'LengthMismatch'
    elif header[1] == 'Complete' and (not attack or attack[4] == 'Complete'):
        status = 'Absent'
    else:
        status = 'Undecided'
    target = attack[1] if attack else ''
    included = status == 'Included'
    if status in ('Included', 'OtherAttack') and target == 'Shorter':
        status = 'NonMinimal'
    first = first_difference(pv, ref)
    side = pv_move = reference_move = upper = ''
    if first is not None:
        side = 'Attacker' if first % 2 == 0 else 'Defender'
        pv_move, reference_move = pv[first], ref[first]
    if side == 'Defender':
        reductions = re.findall(r'^shorter-fork ply=(\d+) reply=(\S+) total_upper=(\d+)$',
                                output, re.M)
        upper = next((n for i, m, n in reductions
                      if int(i) == first + 1 and m == reference_move), '')
    stage, limit = next(((s, n) for i, m, s, n in forks
                         if side == 'Defender' and int(i) == first + 1
                         and reference_move == m), ('', ''))
    return dict(status=status, enumeration=header[1], count=count, twins=len(twins),
                unresolved=unresolved, pending=len(pending), others=len(others),
                included=included, shortest_match=(included and target == 'Least') if target else None,
                target_state=target, others_state=attack[4] if attack else '',
                divergence='' if first is None else first + 1, stage=stage, total_limit=limit,
                divergence_side=side, pv_move=pv_move, reference_move=reference_move,
                total_upper=upper,
                overruns=' '.join(f'{i}/{m}/{state}' for i, m, state in overruns),
                longer=' '.join(f'{i}/{m}/{kind.replace(" ", ",")}'
                                for (i, m), kind in longer.items()))


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('inputs', type=Path)
    parser.add_argument('report', type=Path)
    parser.add_argument('attempts', nargs='+', type=Path)
    parser.add_argument('--binary', type=Path, default=APP/'target/release/ayazume')
    parser.add_argument('--workers', type=int, default=2)
    parser.add_argument('--nodes', type=int, default=50000)
    parser.add_argument('--exact', action='store_true', help='enumerate with the exact MidV3 search')
    args = parser.parse_args()
    if min(args.nodes, args.workers) < 1:
        parser.error('positive node budget and worker count required')
    refs = json.loads(args.inputs.read_text())
    chosen = candidates(args.attempts, refs)

    def evaluate(key):
        row = chosen.get(key)
        sfen, ref = refs[key]
        result = dict(id=key, reference=len(ref), status='NotRun' if row is None else 'NoProposal')
        if row and row['pv'].strip():
            mode = ['--exact'] if args.exact else ['--mid', '--level', '3']
            cmd = [args.binary, sfen, '--pvs-from', row['pv'], *mode, '--nodes', str(args.nodes)]
            output = subprocess.check_output(cmd, text=True, timeout=180)
            pv = row['pv'].split()
            result.update(plies=len(pv), proposal=row['proposal'], ms=row['ms'], nodes=args.nodes)
            result.update(score(output, pv, ref))
        return result

    with ThreadPoolExecutor(args.workers) as pool:
        rows = list(pool.map(evaluate, sorted(refs)))
    with args.report.open('w', newline='') as f:
        writer = csv.DictWriter(f, fieldnames=list(dict.fromkeys(k for r in rows for k in r)))
        writer.writeheader()
        writer.writerows(rows)
    print(Counter(r['status'] for r in rows))
    attempted = sum(r['status'] != 'NotRun' for r in rows)
    if attempted:
        for metric in ('included', 'shortest_match'):
            if metric == 'shortest_match' and not any(r.get('target_state') for r in rows):
                print('shortest_match=Unavailable')
                continue
            hits = sum(bool(r.get(metric)) for r in rows)
            print(f'{metric}={hits}/{attempted} ({hits / attempted:.1%})')


if __name__ == '__main__':
    main()
