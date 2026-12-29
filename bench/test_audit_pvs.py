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
