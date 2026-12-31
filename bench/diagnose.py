"""Compare saved PVs with references after search. No reference enters the solver."""
import argparse
import json
from pathlib import Path
import re
import subprocess
import sys

RELEASE = Path(__file__).resolve().parents[1] / 'target/release'


def diagnose(seed, ref, lines, complete, frames=(), ref_frames=(), *, surplus=None):
    """Use 1-based ply numbers. A replay transposition concerns these lines only."""
    first = next((i for i, (a, b) in enumerate(zip(seed, ref), 1) if a != b), None)
    if not first and len(seed) != len(ref):
        first = min(len(seed), len(ref)) + 1
    result = dict(first=first, rejoin=None, promotion=False)
    if ref in lines:
        reason = 'included'
    elif len(seed) != len(ref):
        reason = 'length'
    elif first is None and complete and surplus:
        reason = 'surplus'
    elif first is None:
        reason = 'excluded' if complete else 'pending'
    elif first % 2:
        reason = 'attack'
        a, b = seed[first - 1], ref[first - 1]
        if a.rstrip('+') == b.rstrip('+'):
            result['promotion'] = True
            if first == len(seed):
                reason = 'final_promotion'
            elif frames and ref_frames:
                result['rejoin'] = next((j for j in range(first + 1, len(seed) + 1)
                                         if frames[j] == ref_frames[j]), None)
    else:
        reason = 'excluded' if complete else 'pending'
    return dict(result, reason=reason)


def measure(binary, sfen, seed, nodes, mid, level=0):
    cmd = [binary, sfen, '--nodes', str(nodes), '--pvs-from', ' '.join(seed)]
    if mid:
        cmd.append('--mid')
    if level:
        cmd.extend(['--level', str(level)])
    header, *rows = subprocess.check_output(cmd, text=True).splitlines()
    meta = dict(re.findall(r'(\w+)=(\w+)', header))
    lines, twins = ([s.split()[1:] for s in rows if s.startswith(kind)]
                    for kind in ('pvs-line ', 'pvs-twin '))
    if (meta['pvs'] not in ('Complete', 'Incomplete') or len(lines) != int(meta['count'])
            or len(twins) != int(meta.get('twins', 0))):
        raise ValueError(header)
    return lines, twins, meta['pvs'] == 'Complete', int(meta['pvs_nodes'])


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('references', type=Path, help='JSON mapping id to [SFEN, USI array]')
    parser.add_argument('--tail', action='store_true')
    parser.add_argument('--nodes', type=int, default=2_000_000)
    parser.add_argument('--level', type=int, default=0, choices=range(51), metavar='0..50')
    args = parser.parse_args()
    refs = json.loads(args.references.read_text(encoding='utf-8'))
    for row in map(json.loads, sys.stdin):
        key, seed = row['id'], row.get('moves')
        if not seed or key not in refs:
            print(json.dumps(dict(id=key, reason='missing')))
            continue
        sfen = row['sfen']
        lines, twins, complete, nodes = measure(RELEASE / 'ayazume', sfen, seed, args.nodes, not args.tail, args.level)
        start, ref = refs[key]

        def replay(board, moves):
            cmd = [RELEASE / 'examples/replay', board, *moves]
            return subprocess.check_output(cmd, text=True).splitlines()

        frames, other = replay(sfen, seed), replay(start, ref)
        if frames[0] != other[0]:
            raise ValueError(f'{key}: different initial positions')
        result = diagnose(seed, ref, lines + twins, complete, frames, other,
                          surplus=row.get('surplus'))
        result.update(id=key, plies=len(seed), reference_plies=len(ref),
                      count=len(lines), twins=len(twins), complete=complete, nodes=nodes,
                      profile='TailV1' if args.tail else 'MidV1')
        if args.level:
            result['level'] = args.level
        print(json.dumps(result), flush=True)


if __name__ == '__main__':
    main()
