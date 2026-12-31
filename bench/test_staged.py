import json
from pathlib import Path
from tempfile import TemporaryDirectory
from unittest import TestCase
from unittest.mock import patch

import staged


class StagedTest(TestCase):
    def test_waves_resume_and_rescore(self):
        calls = []

        def search(binary, sfen, ms, nodes, eager, tt_mb, refine_ms, shorten_ms, exact_ms=0):
            calls.append((sfen, ms, eager, tt_mb))
            pv = ['a'] if sfen == 'one' or ms == 30 else []
            return dict(ms=ms, pv=pv, stage='Search', reason='Deadline',
                        search='NoMate' if sfen == 'three' else 'Unknown', proposal='Replayed')

        with TemporaryDirectory() as tmp:
            out = Path(tmp)
            data = out/'inputs.json'
            inputs = dict(a=['one', ['a']], b=['two', ['b']], c=['three', []])
            data.write_text(json.dumps(inputs))
            argv = ['staged', str(data), tmp, '--binary', __file__, '--workers', '1',
                    '--diversify', '--ms', '10', '20', '30']
            with patch('sys.argv', argv), patch('staged.attempt', search), patch('builtins.print'):
                staged.main()
                self.assertEqual(len(calls), 5)
                self.assertEqual(calls[-2:], [('two', 20, True, 128), ('two', 30, False, 256)])
                waves = json.loads((out/'summary.json').read_text())
                self.assertEqual([r['total'] for r in waves], [1, 1, 2])
                self.assertEqual(waves[1]['failures'], {'Search/Deadline': 1})
                self.assertEqual(waves[-1]['exact'], 0)
                inputs['b'][1] = ['a']
                data.write_text(json.dumps(inputs))
                staged.main()
                self.assertEqual(len(calls), 5)
                self.assertEqual(json.loads((out/'summary.json').read_text())[-1]['exact'], 1)
                argv.extend(['--shorten-ms', '50'])
                staged.main()
                self.assertEqual(len(calls), 10)
                argv.extend(['--exact-ms', '50'])
                staged.main()
                self.assertEqual(len(calls), 15)

    def test_reads_the_rule_length(self):
        out = ('rule=MidV3 rule_length=3 rule_state=Exact rule_nodes=9 line=Replaced line_length_relation=Shorter '
               'assumed_ms=5 sure_ms=7 least_ms=-\n'
               'proposal=Replayed plies=1 surplus=0 pv=G*5b\n'
               'proposal_stage=Complete proposal_reason=Complete proposal_search=Mate proposal_work=1 '
               'proposal_search_ms=0 proposal_proof=Present proposal_verify=Ok proposal_replay=Replayed\n'
               'strict_dfpn=Upper(3)\n')
        with patch('staged.subprocess.run') as run:
            run.return_value.returncode = 0
            run.return_value.stdout = out
            row = staged.attempt('ayazume', 'sfen', 10, 100, False, 64, 0, 0, 20)
            self.assertEqual(run.call_args[0][0][-2:], ['--exact-ms', '20'])
        self.assertEqual(row['line_length_relation'], 'Shorter')
        self.assertEqual((row['assumed_ms'], row['sure_ms'], row['least_ms']), (5, 7, None))
        self.assertEqual((row['rule_length'], row['rule_state'], row['line']), ('3', 'Exact', 'Replaced'))
        self.assertEqual((row['proposal'], row['pv'], row['exact_ms']), ('Replayed', ['G*5b'], 20))
