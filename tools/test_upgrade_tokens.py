"""Synthetic offline tests only. Run with python3 -B tools/test_upgrade_tokens.py."""
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

import upgrade_tokens as upgrade


A, B = 'ab' * 32, 'cd' * 32
P = 'blobs/ab/' + A
U = 'blob:' + A


def write(path, *rows):
    path.write_bytes(b''.join(upgrade.encode(row) + b'\n' for row in rows))


def entity(i, kind, **data):
    return dict(id=i, type=kind, sources=[], data=data)


class Upgrade(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.old, self.index, self.new = (Path(tmp.name) / n for n in ('old', 'index', 'new'))
        self.key = dict(sha256=A, path=P + '.x_1-', size=7, aliases=[P, P + '.jpg'])
        self.unused = dict(sha256=B, path='blobs/cd/' + B + '.bin', size=0, aliases=[])
        write(self.index, self.key, self.unused)
        self.file = entity(1, 'File', blob=A)
        self.file['sources'] = [dict(name='test', id='a', original=A, path=U)]
        write(self.old, self.file)

    def invoke(self, mode='convert'):
        return upgrade.run(mode, self.old, self.index, self.new)

    def test_roundtrip(self):
        entry = dict(blob=A, title=U)
        pair = dict(position=str(-2**63), value=entry)
        write(self.old, self.file, entity(2, 'FileCollection', entries=[entry]),
              entity(3, 'FileCollection', entries=dict(positioned=[pair])),
              entity(4, 'Writing', title=f'[x]({U})', body=f'文[{U}]({U})\r\n'),
              entity(5, 'Comment', message=dict(body=None)),
              entity(6, 'Email', message=dict(body=f'![]({U})')),
              entity(7, 'ChatMessage', message=dict(body=f'<{U}>'), is_system=False))
        counts = self.invoke()
        self.assertEqual(counts, dict(entities=7, files=1, entries=2, sources=1, markdown=3,
                                      referenced=1, unreferenced=1, manifest=2, aliases=2))
        self.assertEqual(self.new.stat().st_mode & 0o777, 0o600)
        self.assertEqual(self.invoke('compare'), counts)
        rows = list(upgrade.rows(self.new, 'test'))
        self.assertEqual(rows[0]['sources'][0]['original'], A + '.x_1-')
        self.assertEqual(rows[0]['sources'][0]['path'], U)
        self.assertEqual(rows[2]['data']['entries']['positioned'][0]['value'],
                         dict(blob=A + '.x_1-', title=U))
        self.assertEqual(rows[3]['data'], dict(title=f'[x]({U})', body=f'文[{U}]({U}.x_1-)\r\n'))
        for obj, field, value in [(rows[0], 'id', 2), (rows[0], 'type', 'Writing'),
                                  (rows[0]['sources'][0], 'original', A + '.jpg'),
                                  (rows[2]['data']['entries']['positioned'][0], 'position', '0'),
                                  (rows[3]['data'], 'body', f'文[{U}]({U}.x_1-)\n'),
                                  (rows[6]['data'], 'is_system', 0)]:
            before = obj[field]
            obj[field] = value
            write(self.new, *rows)
            with self.assertRaises(upgrade.Invalid):
                self.invoke('compare')
            obj[field] = before
        for broken in [rows[:-1], rows + [rows[-1]], rows[::-1]]:
            write(self.new, *broken)
            with self.assertRaises(upgrade.Invalid):
                self.invoke('compare')

    def test_markdown(self):
        unchanged = (f'plain {U} `![]({U})` \\[x]({U}) [{U}](https://example.org)\n\n'
                     f'~~~md\n[]({U})\n~~~\n\n    []({U})\n\n[ok]({U}.x_1-)\n\n')
        def body(url):
            return (unchanged + f'[![a]({url})](<{url}> "{U}") <{url}>\n\n'
                    f'[one][ref] [two][ref]\n\n[ref]: {url}\n')
        write(self.old, entity(1, 'Writing', body=body(U)))
        self.assertEqual(self.invoke()['markdown'], 6)
        self.assertEqual(json.loads(self.new.read_bytes())['data']['body'], body(U + '.x_1-'))
        self.invoke('compare')

    def test_reject_ambiguous_or_missing(self):
        for destination in ['blob&#58;' + A, U + '.jpg', 'blob:' + '0' * 64, U + '?a']:
            write(self.old, self.file, entity(2, 'Writing', body=f'[x]({destination})'))
            with self.assertRaises(upgrade.Invalid):
                self.invoke()
            self.assertFalse(self.new.exists())

    def test_whole_manifest(self):
        for invalid in [dict(self.key, size=x) for x in (-1, 2**63, True)] + [
                dict(self.key, extra=True), dict(self.key, aliases=None),
                dict(self.key, aliases=[P, P]), dict(self.key, aliases=[P + '.x_1-']),
                dict(self.key, aliases=['blobs/cd/' + B]), dict(self.unused, path=P),
                {k: v for k, v in self.key.items() if k != 'aliases'},
                *[dict(self.key, path=x) for x in (P, P + '.A', P + '.a.b', P + '../x',
                                                  P + '.' + 'a' * 191, 'blobs/cd/' + A + '.x')]]:
            write(self.index, invalid)
            with self.assertRaisesRegex(upgrade.Invalid, 'manifest'):
                self.invoke()
        write(self.index, self.key, self.key)
        with self.assertRaises(upgrade.Invalid):
            self.invoke()
        write(self.index, self.unused)
        with self.assertRaises(upgrade.Invalid):
            self.invoke()
        self.assertFalse(self.new.exists())

    def test_strict_json_and_redaction(self):
        for bad in [b'\n', b'\xff', b'{"a":NaN}', b'{"private":{"x":1,"x":2}}',
                    upgrade.encode(self.file)]:
            write(self.old, self.file)
            with self.old.open('ab') as out:
                out.write(bad)
            result = subprocess.run([sys.executable, '-B', upgrade.__file__, 'convert',
                                     self.old, self.index, self.new], capture_output=True)
            self.assertNotEqual(result.returncode, 0)
            self.assertIn(b'line 2', result.stderr)
            self.assertNotIn(A.encode(), result.stderr)
            self.assertNotIn(b'private', result.stderr)
            self.assertFalse(self.new.exists())

    def test_no_clobber(self):
        self.new.write_bytes(b'preserve')
        with self.assertRaises(FileExistsError):
            self.invoke()
        self.assertEqual(self.new.read_bytes(), b'preserve')


if __name__ == '__main__':
    unittest.main()
