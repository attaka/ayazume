import unittest
from diagnose import diagnose


class Diagnosis(unittest.TestCase):
    def test_defense(self):
        s, r = ['a', 'b', 'c'], ['a', 'B', 'c']
        self.assertEqual(diagnose(s, r, [r], False)['reason'], 'included')
        self.assertEqual(diagnose(s, r, [], False)['reason'], 'pending')
        self.assertEqual(diagnose(s, r, [], True)['reason'], 'excluded')
        self.assertEqual(diagnose(s, r + ['d', 'e'], [], False)['reason'], 'length')
        self.assertEqual(diagnose(s, s, [], False)['reason'], 'surplus')

    def test_attack_is_outside_even_on_cutoff(self):
        s, r = ['a', 'b', 'c'], ['a+', 'b', 'c']
        d = diagnose(s, r, [s], False, ['0', 'x', '2', '3'], ['0', 'y', '2', '3'])
        self.assertEqual(d, dict(reason='attack', first=1, rejoin=2, promotion=True))
        self.assertEqual(diagnose(s, ['a', 'b', 'c+'], [s], False)['reason'], 'final_promotion')
