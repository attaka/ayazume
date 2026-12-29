from unittest import TestCase
from audit_pvs import score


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
