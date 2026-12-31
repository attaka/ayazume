import unittest
from unittest.mock import patch
from diagnose import diagnose, measure


class Diagnosis(unittest.TestCase):
    def test_defense(self):
        s, r = ['a', 'b', 'c'], ['a', 'B', 'c']
        self.assertEqual(diagnose(s, r, [r], False)['reason'], 'included')
        self.assertEqual(diagnose(s, r, [], False)['reason'], 'pending')
        self.assertEqual(diagnose(s, r, [], True)['reason'], 'excluded')
        self.assertEqual(diagnose(s, r + ['d', 'e'], [], False)['reason'], 'length')
        self.assertEqual(diagnose(s, s, [], False)['reason'], 'pending')
        self.assertEqual(diagnose(s, s, [], True, surplus=0)['reason'], 'excluded')
        self.assertEqual(diagnose(s, s, [], True, surplus=1)['reason'], 'surplus')

    def test_attack_is_outside_even_on_cutoff(self):
        s, r = ['a', 'b', 'c'], ['a+', 'b', 'c']
        d = diagnose(s, r, [s], False, ['0', 'x', '2', '3'], ['0', 'y', '2', '3'])
        self.assertEqual(d, dict(reason='attack', first=1, rejoin=2, promotion=True))
        self.assertEqual(diagnose(s, ['a', 'b', 'c+'], [s], False)['reason'], 'final_promotion')

    @patch('diagnose.subprocess.check_output')
    def test_review_excludes_pending_lines(self, run):
        run.return_value = ('pvs=Incomplete target_plies=3 count=1 twins=1 pvs_nodes=20\n'
                            'pvs-line a b c\npvs-twin a d e\nreview_rounds=3 pending_lines=1\npending-line a B c\n')
        result = measure('ayazume', 'board', ['a', 'b', 'c'], 20, True, 3)
        self.assertEqual(run.call_args.args[0][-3:], ['--mid', '--level', '3'])
        self.assertEqual(result, ([['a', 'b', 'c']], [['a', 'd', 'e']], False, 20))
