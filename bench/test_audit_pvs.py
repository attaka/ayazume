import csv
from pathlib import Path
from tempfile import TemporaryDirectory
from unittest.mock import patch
from unittest import TestCase
from audit_pvs import main, score


class AuditTest(TestCase):
    def test_distinguishes_partial_and_complete_sets(self):
        pv = ['a', 'b', 'c']
        alt = ['a', 'd', 'e']
        partial = ('pvs=Incomplete target_plies=3 count=1 pvs_nodes=1\n'
                   'pvs-line a b c\nunresolved_forks=1\n'
                   'unresolved-fork ply=2 reply=d stage=Prove total_limit=3\n')
        self.assertEqual(score(partial, pv, pv)['status'], 'Included')
        r = score(partial, pv, alt)
        self.assertEqual((r['status'], r['stage'], r['divergence']), ('Undecided', 'Prove', 2))
        self.assertEqual(score(partial, pv, ['a'])['status'], 'LengthMismatch')
        complete = ('pvs=Complete target_plies=3 count=1 pvs_nodes=10\n'
                    'pvs-line a b c\nunresolved_forks=0\n')
        self.assertEqual(score(complete, pv, alt)['status'], 'Absent')
        with self.assertRaises(ValueError):
            score(partial.replace('unresolved_forks=1', 'unresolved_forks=0'), pv, alt)

    def test_attacker_promotion_is_rejected_even_if_it_matches_reference(self):
        pv = ['8a7a', '3e7a', '2e6e']
        reference = ['8a7a+', '3e7a', '2e6e']
        output = ('pvs=Complete target_plies=3 count=2 pvs_nodes=20\n'
                  'pvs-line 8a7a 3e7a 2e6e\npvs-line 8a7a+ 3e7a 2e6e\n'
                  'unresolved_forks=0\n')
        with self.assertRaisesRegex(ValueError, 'attacker ply 1'):
            score(output, pv, reference)
        defender_alt = ['8a7a', '3e7a+', '2e6e']
        output = output.replace('8a7a+ 3e7a', '8a7a 3e7a+')
        self.assertEqual(score(output, pv, defender_alt)['status'], 'Included')

    def test_other_attacks_in_a_variation_are_counted_apart(self):
        pv = 'a b c d e'.split()
        twin = 'a x g d e'.split()
        output = ('pvs=Complete target_plies=5 count=2 twins=1 pvs_nodes=20\n'
                  'pvs-line a b c d e\npvs-line a x c d e\npvs-twin a x g d e\n'
                  'unresolved_forks=0\n')
        r = score(output, pv, twin)
        self.assertEqual((r['status'], r['count'], r['twins']), ('Included', 2, 1))
        with self.assertRaisesRegex(ValueError, 'inconsistent PV'):
            score(output.replace('twins=1', 'twins=0'), pv, twin)

    def test_lines_beside_the_seed_are_told_apart(self):
        pv, other, held = 'a b c'.split(), 'x b c'.split(), 'a y c'.split()
        output = ('pvs=Incomplete target_plies=3 count=1 twins=0 pvs_nodes=20\n'
                  'pvs-line a b c\n'
                  'target_state=Open others=1 open_checks=2 others_state=Incomplete\n'
                  'pvs-other x b c\nunresolved_forks=1\n'
                  'unresolved-fork ply=2 reply=b stage=Shorten total_limit=1\n'
                  'pending-line a y c\n')
        r = score(output, pv, other)
        self.assertEqual((r['status'], r['others'], r['others_state'], r['target_state']),
                         ('OtherAttack', 1, 'Incomplete', 'Open'))
        self.assertEqual(score(output, pv, held)['status'], 'Pending')
        # A search for other checks that was cut off rules nothing out.
        done = ('pvs=Complete target_plies=3 count=1 twins=0 pvs_nodes=20\npvs-line a b c\n'
                'target_state=Least others=0 open_checks=1 others_state=Incomplete\n'
                'unresolved_forks=0\n')
        self.assertEqual(score(done, pv, other)['status'], 'Undecided')
        done = done.replace('open_checks=1 others_state=Incomplete',
                            'open_checks=0 others_state=Complete')
        self.assertEqual(score(done, pv, other)['status'], 'Absent')
        with self.assertRaisesRegex(ValueError, 'beside the seed'):
            score(output.replace('others=1', 'others=0'), pv, other)

    def test_first_difference_diagnostics_are_specific_to_the_reply_and_ply(self):
        pv = 'a b c d e'.split()
        output = ('pvs=Incomplete target_plies=5 count=1 pvs_nodes=20\n'
                  'pvs-line a b c d e\nunresolved_forks=1\n'
                  'shorter-fork ply=2 reply=x total_upper=3\n'
                  'unresolved-fork ply=4 reply=x stage=Shorten total_limit=5\n')
        early = score(output, pv, 'a x c d e'.split())
        self.assertEqual((early['divergence_side'], early['pv_move'], early['reference_move']),
                         ('Defender', 'b', 'x'))
        self.assertEqual((early['total_upper'], early['total_limit']), ('3', ''))
        late = score(output, pv, 'a b c x e'.split())
        self.assertEqual((late['total_upper'], late['total_limit']), ('', '5'))
        self.assertEqual(score(output, pv, 'a y c d e'.split())['total_upper'], '')
        self.assertEqual(score(output, pv, 'a b x d e'.split())['divergence_side'], 'Attacker')
        self.assertEqual(score(output, pv, ['a'])['divergence_side'], '')

    def test_membership_and_minimality_are_independent(self):
        pv = '2c2a 1a1b 2a2b+'.split()
        for target in ('Shorter', 'Open', 'Least', 'Longer'):
            output = ('pvs=Complete target_plies=3 count=1 twins=0 pvs_nodes=38\n'
                      'pvs-line 2c2a 1a1b 2a2b+\n'
                      f'target_state={target} others=0 open_checks=0 others_state=Complete\n'
                      'unresolved_forks=0\n')
            row = score(output, pv, pv)
            self.assertTrue(row['included'])
            self.assertEqual(row['shortest_match'], target == 'Least')
            self.assertEqual(row['status'], 'NonMinimal' if target == 'Shorter' else 'Included')
            self.assertFalse(score(output, pv, ['x'])['shortest_match'])

    def test_partial_run_and_failed_retry(self):
        with TemporaryDirectory() as tmp:
            refs, attempts, report = (Path(tmp)/name for name in ('refs', 'attempts', 'report'))
            refs.write_text('{"a":["s",["m"]],"b":["s",["m"]],"c":["s",["m"]]}')
            attempts.write_text('id,sfen,pv,proposal,ms\na,s,m,first,1\na,s,,retry,2\nb,s,,first,1\n')
            output = ('pvs=Complete target_plies=1 count=1 pvs_nodes=1\n'
                      'pvs-line m\nunresolved_forks=0\n')
            with patch('sys.argv', ['audit', str(refs), str(report), str(attempts)]), \
                    patch('subprocess.check_output', return_value=output) as run:
                main()
                run.assert_called_once()
            with report.open(newline='') as f:
                rows = list(csv.DictReader(f))
            self.assertEqual([r['status'] for r in rows], ['Included', 'NoProposal', 'NotRun'])
            self.assertEqual(rows[0]['proposal'], 'first')

    def test_overrun_takes_precedence_over_replayed_seed(self):
        pv = ['a', 'b', 'c']
        output = ('pvs=Complete target_plies=3 count=1 pvs_nodes=10\n'
                  'pvs-line a b c\nunresolved_forks=0\n')
        for result, expected in [('Outlasts', 'Outlasted'), ('Unknown', 'Undecided'),
                                 ('Collapsed', 'Included')]:
            report = output + f'overrun-fork ply=2 reply=d result={result} nodes=0\n'
            self.assertEqual(score(report, pv, pv)['status'], expected)

    def test_longer_variation_with_surplus_is_separate(self):
        pv = ['a', 'b', 'c']
        output = ('pvs=Complete target_plies=3 count=1 pvs_nodes=10\n'
                  'pvs-line a b c\nunresolved_forks=0\n')

        def report(*kinds):
            return score(output + ''.join(
                f'overrun-fork ply=2 reply={m} result=Outlasts nodes=0\n'
                f'longer-fork ply=2 reply={m} {kind}　説明\n'
                for m, kind in zip('def', kinds)), pv, pv)
        forced, futile = 'over=2 surplus=Forced', 'over=Futile'
        r = report(forced, futile)
        self.assertEqual(r['status'], 'LongerWithSurplus')
        self.assertEqual(r['longer'], '2/d/over=2,surplus=Forced 2/e/over=Futile')
        for other in ('over=2 surplus=Avoidable', 'over=Beyond2', 'over=Unknown'):
            self.assertEqual(report(forced, other)['status'], 'Outlasted')
        self.assertEqual(report(futile)['status'], 'Outlasted')
        unknown = output + ('overrun-fork ply=2 reply=d result=Outlasts nodes=0\n'
                            f'longer-fork ply=2 reply=d {forced}\n'
                            'overrun-fork ply=2 reply=e result=Unknown nodes=0\n')
        self.assertEqual(score(unknown, pv, pv)['status'], 'Undecided')
