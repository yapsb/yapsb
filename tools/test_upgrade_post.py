"""Synthetic checks: python3 -B tools/test_upgrade_post.py"""
import hashlib
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

if __package__:
    from . import upgrade_post as upgrade
else:
    import upgrade_post as upgrade


MIN, MAX = -(1 << 63), (1 << 63) - 1
BLOB = hashlib.sha256(b'abc').hexdigest() + '.txt'
TEXT = ' private-synthetic\r\n[灯](entity:5)\n'
COUNTS = dict(entities=17, sources=5, publications=2, comments=3, posts=5,
              direct_replies=1, nested_replies=2)


def entity(number, kind, **data):
    return dict(id=number, type=kind, sources=[], data=data)


def source(key):
    return dict(name='stage', id=key, path='private-synthetic/path', original=BLOB)


def positioned(*values, start=0):
    return dict(positioned=[dict(position=str(i), value=v) for i, v in enumerate(values, start)])


def record(creator='1'):
    return dict(created='2024-01', creator=creator, subjects=['4', '3'], tags=['灯', '台'])


def content():
    return dict(record=record(), title='道具')


def fixture():
    rows = [
        entity(1, 'Identity', namespace=None, value=None, name='甲', relation=None, members=None),
        entity(2, 'Identity', namespace=None, value=None, name=None, relation=None,
               members=[dict(identity='1', role='灯光'), dict(identity='1', role=None)]),
        entity(3, 'Contact', name='甲', aliases=['乙', '丙'], identities=['2', '1'],
               is_self=True, birthday=None, relation=None),
        entity(4, 'Contact', name='丁', aliases=[], identities=[], is_self=False,
               birthday='2020', relation=None),
        entity(5, 'File', content=content(), blob=BLOB),
        entity(6, 'FileCollection', content=content(), entries=[dict(title='灯', blob=BLOB)]),
        entity(7, 'Writing', content=content(), body=TEXT, updated='2025'),
        entity(8, 'Publication', record=record('2'), body='7', attachments=dict(positioned=[
            dict(position=str(i), value=v) for i, v in [(MIN, '6'), (-2, '5'), (MAX, '6')]]),
            device='相机', location='舞台', reads=MAX, likes=0, like_users=['1', '1', '2']),
        entity(9, 'Comment', record=record('2'), contents=['16'], publication='8', reply_to=None),
        entity(10, 'Email', record=record(), body='7', attachments=['5', '7'], to=['2', '1'],
               cc=[], bcc=positioned('1', start=-9), title='主题', message_id='m', reply_to=None),
        entity(11, 'ChatMessage', record=record(), contents=['7', '6', '7'], group='2',
               position='00000000000000000000', is_system=False, reply_to=None),
        entity(12, 'ChatMessage', record=record(None), contents=positioned('5', start=5),
               group='2', position='18446744073709551615', is_system=None, reply_to='11'),
        entity(13, 'Email', record=record(), body=None, attachments=[], to=[], cc=[], bcc=[],
               title=None, message_id=None, reply_to='10'),
        entity(14, 'Comment', record=record(), contents=positioned('7'), publication='8', reply_to='40'),
        entity(15, 'Publication', record=record(), body=None, attachments=['6', '7', '6'],
               device=None, location=None, reads=None, likes=None, like_users=[]),
        entity(16, 'Writing', content=content(), body=TEXT, updated=None),
        entity(40, 'Comment', record=record(None), contents=['16'], publication='8', reply_to='9'),
    ]
    rows[6]['sources'] = [source('text')]
    rows[7]['sources'] = [source('b'), source('a')]
    rows[8]['sources'] = [source('comment')]
    rows[10]['sources'] = [source('chat')]
    return rows


def write(path, rows):
    with path.open('wb') as stream:
        for row in rows:
            stream.write(json.dumps(row).encode() + b'\n')


def load(path):
    return [json.loads(line) for line in path.read_bytes().splitlines()]


def data_by_id(rows):
    return {row['id']: row['data'] for row in rows}


class Upgrade(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        root = Path(tmp.name)
        self.old, self.new, self.export = root / 'private-old', root / 'new', root / 'private-export'
        write(self.old, fixture())

    def convert(self):
        return upgrade.run('convert', self.old, self.new)

    def compare(self):
        return upgrade.run('compare', self.old, self.export)

    def test_exact_mapping_and_independent_inverse(self):
        before = self.old.read_bytes()
        self.assertEqual(self.convert(), COUNTS)
        expected = fixture()
        for row in expected:
            n = row['id']
            if n in (8, 15):
                row['type'] = 'Post'
                row['data']['reply_to'] = None
            elif n in (9, 14, 40):
                row['type'] = 'Post'
                creator, body, to = {9: ('2', '16', '8'), 14: ('1', '7', '40'),
                                     40: (None, '16', '9')}[n]
                row['data'] = dict(record=record(creator), body=body, reply_to=to, attachments=[],
                                   device=None, location=None, reads=None, likes=None, like_users=[])
        self.assertEqual(load(self.new), expected)
        write(self.export, expected)
        with patch.object(upgrade, 'convert_row', side_effect=AssertionError):
            self.assertEqual(self.compare(), COUNTS)
        self.assertEqual(self.old.read_bytes(), before)

    def test_sets_and_lists(self):
        self.convert()
        rows = load(self.new)
        rows[7]['sources'].reverse()
        data = data_by_id(rows)
        for n, key in [(2, 'members'), (3, 'aliases'), (3, 'identities'), (10, 'attachments')]:
            data[n][key].reverse()
        for n in (5, 6, 7, 8, 9, 10, 11, 40):
            rec = data[n].get('content', data[n])['record']
            rec['subjects'].reverse()
            rec['tags'].reverse()
        for n, key in [(6, 'entries'), (8, 'like_users'), (9, 'like_users'), (9, 'attachments'),
                       (10, 'to'), (10, 'cc'), (11, 'contents'), (15, 'attachments')]:
            data[n][key] = positioned(*data[n][key])
        write(self.export, rows)
        self.assertEqual(self.compare(), COUNTS)
        data[10]['bcc'] = ['1']  # Same value at a different position.
        write(self.export, rows)
        with self.assertRaises(upgrade.Invalid):
            self.compare()

    def test_convert_rejections(self):
        rows = fixture()
        d = data_by_id(rows)
        bad_contents = [None, [], positioned(), ['5'], ['6'], ['7', '7'], ['7', '5'], ['5', '7'],
                        positioned('7', start=1), positioned('7', start=-1), positioned('7', '16'),
                        [None], ['99'], ['1'], [7], ['07'], ['７'], {'deferred': True}]
        cases = [(d[9], 'contents', c) for c in bad_contents] + [
            (rows[0], 'id', n) for n in (True, 0, -1, '1', MAX + 1)] + [
            (rows[1], 'id', 1), (rows[0], 'type', 'Post'), (rows[7], 'base', {}),
            (rows[0], 'sources', [source('a')]), (rows[1], 'sources', [source('c')] * 2),
            (d[1], 'members', [dict(identity='2', role=None)]), (d[7], 'body', '  '),
            (d[7]['content']['record'], 'creator', '3'), (d[8]['record'], 'creator', '99'),
            (d[8], 'body', '5'), (d[8], 'like_users', ['3']), (d[8], 'reply_to', None),
            (d[8], 'device', 1), (d[8], 'location', False),
            (d[8], 'likes', False), (d[15], 'attachments', []), (d[15], 'attachments', ['8']),
            (d[9]['record'], 'creator', '3'), (d[9]['record'], 'base', {}),
            (d[9]['record'], 'tags', ['灯', '灯']), (d[9]['record'], 'subjects', ['1']),
            (d[9], 'publication', '9'), (d[9], 'publication', '90'), (d[9], 'publication', '15'),
            (d[9], 'reply_to', '9'), (d[9], 'reply_to', '14'), (d[9], 'reply_to', '8'),
            (d[9], 'reply_to', '99'), (d[9], 'reply_to', ''), (d[9], 'reply_to', False),
            (d[10], 'attachments', ['5', '5']), (d[11]['record'], 'creator', '2'),
            (d[11], 'group', '1'), (d[12], 'position', d[11]['position']), (d[12], 'reply_to', '9'),
        ] + [(d[14]['contents']['positioned'][0], 'position', p)
             for p in ('-0', '00', '+0', ' 0', '０', False, 0, None)]
        for i, (obj, key, value) in enumerate(cases):
            with self.subTest(case=i):
                with patch.dict(obj, {key: value}):
                    write(self.old, rows)
                with self.assertRaises(upgrade.Invalid):
                    self.convert()
                self.assertFalse(self.new.exists())

    def test_reexport_tampering(self):
        self.convert()
        rows = load(self.new)
        d = data_by_id(rows)
        cases = [
            (rows[0], 'id', True), (rows[1], 'id', 1), (rows[-1], 'id', 41),
            (rows[7], 'type', 'Publication'), (rows[8], 'type', 'Comment'),
            (rows[7]['sources'][0], 'path', ''), (rows[8]['sources'][0], 'original', None),
            (rows[8], 'sources', []), (d[1], 'members', []), (d[2]['members'][0], 'role', '改'),
            (d[3], 'is_self', 1), (d[4], 'birthday', None), (d[5], 'blob', ''),
            (d[6]['entries'][0], 'title', '改'), (d[7], 'body', TEXT.replace('\r\n', '\n')),
            (d[7]['content']['record'], 'tags', []), (d[7], 'updated', None),
            (d[8]['record'], 'created', '2024'), (d[8], 'body', None), (d[8], 'location', None),
            (d[8], 'reply_to', '15'), (d[8], 'likes', None), (d[8], 'like_users', ['1', '2', '1']),
            (d[8]['attachments']['positioned'][1], 'position', '1'), (d[8], 'reads', MAX - 1),
            (d[9]['record'], 'creator', '1'), (d[9]['record'], 'subjects', ['3']),
            (d[9], 'body', '7'), (d[9], 'body', None), (d[9], 'reply_to', None),
            (d[9], 'reply_to', '15'), (d[9], 'reply_to', '14'), (d[9], 'reply_to', '7'),
            (d[9], 'reply_to', '99'), (d[9], 'reply_to', '08'), (d[9], 'attachments', ['7']),
            (d[9], 'like_users', ['1']), (d[9], 'likes', 0), (d[9], 'reads', 0),
            (d[9], 'device', '改'), (d[9], 'location', ''), (d[9], 'root', '8'),
            (d[10], 'to', ['1', '2']), (d[11], 'is_system', 0), (d[11], 'contents', ['7', '6']),
            (d[12], 'reply_to', None), (d[13], 'reply_to', None), (d[14], 'reply_to', '9'),
            (d[15], 'attachments', ['6', '7']), (d[16]['content'], 'title', None),
            (d[40], 'reply_to', '8'), (d[40]['record'], 'tags', []),
        ]
        for i, (obj, key, value) in enumerate(cases):
            with self.subTest(case=i):
                with patch.dict(obj, {key: value}):
                    write(self.export, rows)
                with self.assertRaises(upgrade.Invalid):
                    self.compare()
        for invalid in [rows[:-1], rows[::-1], rows + [dict(rows[-1], id=41)], rows + [None]]:
            write(self.export, invalid)
            with self.assertRaises(upgrade.Invalid):
                self.compare()

    def test_old_publication_must_match_independently_reconstructed_root(self):
        self.convert()
        self.export.write_bytes(self.new.read_bytes())
        rows = fixture()
        for row in rows:
            if row['type'] == 'Comment':
                row['data']['publication'] = '15'  # Different but internally consistent old tree.
        write(self.old, rows)
        with self.assertRaises(upgrade.Invalid):
            self.compare()

    def test_deep_forward_references_and_cycles(self):
        rows = fixture()[:8]
        for i in range(9, 3010):
            rows.append(entity(i, 'Comment', record=record(), contents=['7'], publication='8',
                               reply_to=str(i + 1) if i < 3009 else None))
        write(self.old, rows)
        self.assertEqual(self.convert()['nested_replies'], 3000)
        exported = load(self.new)
        write(self.export, exported)
        self.assertEqual(self.compare()['direct_replies'], 1)
        exported[-1]['data']['reply_to'] = '9'
        write(self.export, exported)
        with self.assertRaisesRegex(upgrade.Invalid, 'cyclic'):
            self.compare()
        rows[-1]['data']['reply_to'] = '9'
        write(self.old, rows)
        with self.assertRaisesRegex(upgrade.Invalid, 'cyclic'):
            upgrade.run('convert', self.old, self.old.parent / 'cycle')

    def test_empty_and_maximum_id(self):
        write(self.old, [])
        self.assertEqual(sum(self.convert().values()), 0)
        write(self.export, [])
        self.assertEqual(sum(self.compare().values()), 0)
        rows = fixture()[:9]
        rows[-1]['id'] = MAX
        rows[-1]['data']['contents'] = ['7']
        write(self.old, rows)
        path = self.old.parent / 'max'
        upgrade.run('convert', self.old, path)
        self.assertEqual(load(path)[-1]['id'], MAX)
        upgrade.run('compare', self.old, path)

    def test_no_overwrite_or_partial_output(self):
        before = self.old.read_bytes()
        self.export.symlink_to(self.new)
        for dest in [self.old, self.export]:
            with self.assertRaises(FileExistsError):
                upgrade.run('convert', self.old, dest)
        with patch.object(os, 'fsync', side_effect=OSError), self.assertRaises(OSError):
            self.convert()
        self.assertEqual(set(self.old.parent.iterdir()), {self.old, self.export})
        self.assertEqual(self.old.read_bytes(), before)
        self.convert()
        self.assertEqual(self.new.stat().st_mode & 0o777, 0o600)

    def test_late_collision(self):
        link = os.link

        def race(source, dest):
            with dest.open('xb') as other:
                other.write(b'other writer')
            link(source, dest)

        with patch.object(os, 'link', race), self.assertRaises(FileExistsError):
            self.convert()
        self.assertEqual(self.new.read_bytes(), b'other writer')

    def test_mutation_between_passes(self):
        def change_after(index, path):
            def changed(stream, digest):
                result = index(stream, digest)
                # Semantically equivalent: only the cross-pass digest can detect this.
                path.write_bytes(path.read_bytes().replace(b'\n', b' \n'))
                return result
            return changed

        with patch.object(upgrade, 'index_old', change_after(upgrade.index_old, self.old)):
            with self.assertRaisesRegex(upgrade.Invalid, 'changed'):
                self.convert()
        self.assertFalse(self.new.exists())
        write(self.old, fixture())
        self.convert()
        self.export.write_bytes(self.new.read_bytes())
        with patch.object(upgrade, 'post_roots', change_after(upgrade.post_roots, self.export)):
            with self.assertRaisesRegex(upgrade.Invalid, 'changed'):
                self.compare()

    def test_cli_strict_json_and_redaction(self):
        def cli(mode, target):
            return subprocess.run([sys.executable, '-B', upgrade.__file__, mode, self.old, target],
                                  capture_output=True)

        original = self.old.read_bytes()
        for invalid in (b'\n', b'\xff', b'{"private":NaN}', b'{"private":0.1}', b'{"private":',
                        b'{"private":"\\udfff"}'):
            self.old.write_bytes(original + invalid)
            result = cli('convert', self.new)
            self.assertNotEqual(result.returncode, 0)
            self.assertFalse(result.stdout or self.new.exists())
            self.assertNotIn(b'private', result.stderr)
            self.assertNotIn(b'Traceback', result.stderr)
        self.old.write_bytes(original.replace(b'"creator": "1"', b'"creator": null, "creator": "1"', 1))
        with self.assertRaisesRegex(upgrade.Invalid, 'duplicate JSON key'):
            self.convert()
        self.old.write_bytes(original)
        for mode in ['convert', 'compare']:
            result = cli(mode, self.new)
            self.assertEqual(result.returncode, 0)
            self.assertEqual(result.stderr, b'')
            self.assertEqual(json.loads(result.stdout), COUNTS)
        for result in [cli('convert', self.new), cli('compare', self.export), cli('private', self.old)]:
            self.assertNotEqual(result.returncode, 0)
            self.assertNotIn(b'private', result.stderr)
            self.assertNotIn(b'Traceback', result.stderr)
        self.export.write_bytes(self.new.read_bytes().replace(b'"tags":', b'"tags":[],"tags":', 1))
        with self.assertRaisesRegex(upgrade.Invalid, 'duplicate JSON key'):
            self.compare()

    @unittest.skipUnless(os.getenv('YAPSB_05') and os.getenv('YAPSB_06'),
                         'requires trusted 0.5 and 0.6 executables')
    def test_real_cli_restore_and_reexport(self):
        old, new = (Path(os.environ[k]).resolve(strict=True) for k in ('YAPSB_05', 'YAPSB_06'))
        root = self.old.parent.resolve(strict=True)
        inventory = root / 'inventory'
        inventory.write_text(BLOB + '\n', encoding='utf-8')

        def restore(cli, folder, source):
            def run(*args, body=None):
                result = subprocess.run([cli, '-C', folder, *args], cwd=root, input=body,
                                        env={'HOME': str(root), 'TMPDIR': str(root)}, capture_output=True)
                self.assertEqual(result.returncode, 0, result.stderr)
                return result.stdout

            folder.mkdir(mode=0o700)
            run('restore-jsonl', source, '--inventory', inventory, '--library-id', 'f' * 32)
            run('put', '-', '--ext', 'txt', body=b'abc')
            run('verify', '--originals')
            return run('export-jsonl')

        raw = root / 'raw'
        write(raw, fixture())
        self.old.write_bytes(restore(old, root / 'work', raw))
        self.assertEqual(self.convert(), COUNTS)
        self.export.write_bytes(restore(new, root / 'stage', self.new))
        self.assertEqual(self.compare(), COUNTS)


if __name__ == '__main__':
    unittest.main()
