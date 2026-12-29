import json
from pathlib import Path
from tempfile import TemporaryDirectory
from unittest import TestCase
from unittest.mock import patch

import staged


class StagedTest(TestCase):
    def test_waves_resume_and_rescore(self):
        calls = []

        def search(binary, sfen, ms, nodes, eager, tt_mb, refine_ms, shorten_ms):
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
