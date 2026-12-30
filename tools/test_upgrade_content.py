"""Synthetic checks: python3 -B tools/test_upgrade_content.py"""
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

import upgrade_content as upgrade


MIN, MAX = -(1 << 63), (1 << 63) - 1
BLOB = 'ab' * 32 + '.txt'
BLANK = ' \n\u3000\t\u2007'
TEXT = ' private-synthetic\r\n[灯](entity:5)\n'
COUNTS = dict(entities=16, sources=3, bodies=3, patches=0, blanks=2, ledger=9)


def entity(number, kind, **data):
    return dict(id=number, type=kind, sources=[], data=data)


def source(key):
    return dict(name='stage', id=key, path='private-synthetic/path', original=BLOB)


def positioned(*values, start=0):
    return dict(positioned=[dict(position=str(i), value=v) for i, v in enumerate(values, start)])


def sparse(*values):
    return dict(positioned=[dict(position=str(i), value=v) for i, v in zip((MIN, -2, MAX), values)])


def record():
    return dict(created='2024-01', creator='1', subjects=['4', '3'])


def resource():
    return dict(record=record(), title='道具', tags=['z', 'a'])


def files():
    return [dict(resource='6', title=None), dict(resource='5', title='图'),
            dict(resource='6', title='原名\r\n')]


def message(body, attachments):
    return dict(record=record(), body=body, files=attachments)


def fixture():
    rows = [
        entity(1, 'Identity', namespace=None, value=None, name='甲', relation=None, members=None),
        entity(2, 'Identity', namespace=None, value=None, name=None, relation=None,
               members=[dict(identity='1', role='灯光'), dict(identity='1', role=None)]),
        entity(3, 'Contact', name='甲', aliases=['乙', '丙'], identities=['2', '1'],
               is_self=True, birthday=None, relation=None),
        entity(4, 'Contact', name='丁', aliases=[], identities=[], is_self=False,
               birthday='2020', relation=None),
        entity(5, 'File', resource=resource(), blob=BLOB),
        entity(6, 'FileCollection', resource=resource(), entries=[dict(title='道具', blob=BLOB)]),
        entity(7, 'Writing', record=record(), body=TEXT, title='剧本', tags=['b', 'a'], updated='2025'),
        entity(8, 'Publication', record=record(), writing='7', files=sparse(*files()), device='灯',
               location='舞台', reads=1, likes=2, like_users=['1', '2']),
        entity(9, 'Comment', message=message('好', files()), publication='8', reply_to=None),
        entity(10, 'Email', message=message(TEXT, sparse(*files())), to=['2', '1'], cc=[],
               bcc=positioned('1', start=-9), title='主题', message_id='m', reply_to=None),
        entity(11, 'ChatMessage', message=message('好', sparse(*files())), group='2',
               position='00000000000000000000', is_system=False, reply_to=None),
        entity(12, 'ChatMessage', message=message(BLANK, files()), group='2',
               position='18446744073709551615', is_system=None, reply_to='11'),
        entity(13, 'Email', message=message(None, []), to=[], cc=[], bcc=[], title=None,
               message_id=None, reply_to='10'),
        entity(14, 'Comment', message=message(None, files()), publication='8', reply_to='9'),
        entity(15, 'Publication', record=record(), writing=None, files=files(), device=None,
               location=None, reads=None, likes=None, like_users=[]),
        entity(40, 'Email', message=message('', []), to=[], cc=[], bcc=[], title=None,
               message_id=None, reply_to=None),
    ]
    rows[1]['sources'] = [source('b'), source('a')]
    rows[10]['sources'] = [source('chat')]
    rows[9]['data']['message']['record'].update(creator=None, created=None)
    return rows


def edits():
    return [dict(id=number, before=before, after=f'替换{number}\r\n')
            for number, before in [(11, '好'), (7, TEXT), (9, '好'), (10, TEXT)]]


def write(path, rows):
    path.write_bytes(b''.join(json.dumps(row).encode() + b'\n' for row in rows))


def load(path):
    return [json.loads(line) for line in path.read_bytes().splitlines()]


class Upgrade(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        root = Path(tmp.name)
        self.old, self.new, self.log = root / 'private-old', root / 'new', root / 'private-log'
        self.export, self.patch = root / 'export', root / 'private-edits'
        write(self.old, fixture())

    def convert(self, patches=None):
        return upgrade.run('convert', self.old, self.new, self.log, patches)

    def compare(self, patches=None):
        return upgrade.run('compare', self.old, self.export, self.log, patches)

    def test_mapping_and_independent_inverse(self):
        before = self.old.read_bytes()
        self.assertEqual(self.convert(), COUNTS)
        old = {r['id']: r for r in fixture()}
        rows = {r['id']: r for r in load(self.new)}
        data = {n: row['data'] for n, row in rows.items()}
        self.assertEqual(list(rows), list(old) + [41, 42, 43])
        for n in old:
            self.assertEqual(rows[n]['sources'], old[n]['sources'])
            self.assertEqual(rows[n]['type'], old[n]['type'])
        for n in (1, 2, 3, 4):
            self.assertEqual(rows[n], old[n])
        for n, key in ((5, 'blob'), (6, 'entries')):
            self.assertEqual(data[n]['content'], dict(record=dict(record(), tags=['z', 'a']), title='道具'))
            self.assertEqual(data[n][key], old[n]['data'][key])
        self.assertEqual(data[7], dict(content=dict(record=dict(record(), tags=['b', 'a']),
                                                  title='剧本'), body=TEXT, updated='2025'))
        links = ['6', '5', '6']
        self.assertEqual(data[8]['body'], '7')
        self.assertEqual(data[8]['attachments'], sparse(*links))
        self.assertIsNone(data[15]['body'])
        self.assertEqual(data[15]['attachments'], links)
        self.assertEqual(data[9]['contents'], ['41'] + links)
        self.assertEqual(data[10]['body'], '42')
        self.assertCountEqual(data[10]['attachments'], ['5', '6'])
        self.assertEqual(data[11]['contents'], ['43'] + links)
        for n in (12, 14):
            self.assertEqual(data[n]['contents'], links)
        for n in (13, 40):
            self.assertIsNone(data[n]['body'])
            self.assertEqual(data[n]['attachments'], [])
        for n in (8, 9, 11, 12, 13, 14, 15, 40):
            self.assertEqual(data[n]['record'], dict(record(), tags=[]))
        for n, owner in [(41, 9), (42, 10), (43, 11)]:
            original = old[owner]['data']['message']
            meta = dict(original['record'], tags=[], subjects=[])
            self.assertEqual(rows[n]['type'], 'Writing')
            self.assertEqual(rows[n]['sources'], [dict(name='yapsb/0.4/body', id=str(owner),
                                                       path=None, original=None)])
            self.assertEqual(data[n], dict(content=dict(record=meta, title=None),
                                           body=original['body'], updated=None))
        log = {r['id']: r for r in load(self.log)}
        self.assertEqual(list(log), [8, 9, 10, 11, 12, 13, 14, 15, 40])
        self.assertEqual([r['body_id'] for r in log.values()], [7, 41, 42, 43] + [None] * 5)
        self.assertEqual(log[12]['blank'], BLANK)
        self.assertEqual(log[40]['blank'], '')
        for n, entry in log.items():
            original = old[n]['data']
            self.assertEqual(entry['files'], original.get('message', original)['files'])
            self.assertIsNone(entry['patch'])
        write(self.export, rows.values())
        with patch.object(upgrade, 'convert_row', side_effect=AssertionError):
            self.assertEqual(self.compare(), COUNTS)
        self.assertEqual(self.old.read_bytes(), before)

    def test_set_order_and_list_encoding(self):
        self.convert()
        rows = load(self.new)
        rows[1]['sources'].reverse()
        data = {r['id']: r['data'] for r in rows}
        for n, key in [(2, 'members'), (3, 'aliases'), (3, 'identities'), (10, 'attachments')]:
            data[n][key].reverse()
        for n in [5, 6, 7]:
            data[n]['content']['record']['tags'].reverse()
        data[11]['record']['subjects'].reverse()
        for n, key in [(6, 'entries'), (8, 'like_users'), (9, 'contents'), (10, 'to'),
                       (10, 'cc'), (11, 'contents'), (15, 'attachments')]:
            data[n][key] = positioned(*data[n][key])
        write(self.export, rows)
        self.assertEqual(self.compare(), COUNTS)
        data[10]['bcc'] = ['1']  # same values, wrong position
        write(self.export, rows)
        with self.assertRaises(upgrade.Invalid):
            self.compare()

    def test_explicit_body_changes(self):
        write(self.patch, edits())
        counts = dict(COUNTS, patches=4, ledger=10)
        self.assertEqual(self.convert(self.patch), counts)
        rows = load(self.new)
        data = {r['id']: r['data'] for r in rows}
        log = {r['id']: r for r in load(self.log)}
        for edit in edits():
            owner = edit['id']
            target = {7: 7, 9: 41, 10: 42, 11: 43}[owner]
            self.assertEqual(data[target]['body'], edit['after'])
            self.assertEqual(log[owner]['patch'], edit)
            self.assertEqual(log[owner]['body_id'], target)
        write(self.export, rows)
        self.assertEqual(self.compare(self.patch), counts)
        with self.assertRaises(upgrade.Invalid):
            self.compare()
        data[7]['body'] = TEXT
        write(self.export, rows)
        with self.assertRaises(upgrade.Invalid):
            self.compare(self.patch)
        self.export.write_bytes(self.new.read_bytes())
        log[9]['patch']['after'] = '其他'
        write(self.log, log.values())
        with self.assertRaises(upgrade.Invalid):
            self.compare(self.patch)

    def test_reject_bad_edits(self):
        good = edits()[1]
        invalid = [[good, good], [good, dict(good, id=41)], [dict(good, extra=1)],
                   [dict(good, before=good['after'], after=TEXT)], [dict(good, before=TEXT.strip())],
                   [dict(good, id=12, before=BLANK)], [dict(good, id=13, before=None)],
                   [dict(id=7, before=TEXT)]]
        invalid += [[dict(good, id=n)] for n in [True, -1, 0, 5, 8, '7', MAX + 1]]
        invalid += [[dict(good, after=v)] for v in [None, False, 0, '', BLANK, TEXT]]
        for i, values in enumerate(invalid):
            with self.subTest(case=i):
                write(self.patch, values)
                with self.assertRaises(upgrade.Invalid):
                    self.convert(self.patch)
                self.assertFalse(self.new.exists() or self.log.exists())

    def test_old_input_rejections(self):
        rows = fixture()
        publication = rows[7]['data']
        entries = publication['files']['positioned']
        bad_source = dict(source('9'), name='yapsb/0.4/body')
        cases = [(rows[0], 'id', n) for n in [True, 0, -1, MAX + 1, '1']] + [
            (rows[0], 'type', 'Chat'), (rows[1], 'id', 1), (rows[-1], 'id', MAX - 2),
            (rows[-1], 'sources', [bad_source]), (rows[0], 'sources', [source('a')]),
            (rows[0], 'sources', [dict(source('c'), original='bad')]),
            (rows[1]['data'], 'members', [dict(identity='1', role=None)] * 2),
            (rows[4]['data'], 'content', {}), (rows[5]['data']['resource'], 'tags', ['a', 'a']),
            (rows[6]['data']['record'], 'base', {}), (rows[6]['data'], 'body', ' '),
            (publication, 'writing', '5'), (publication, 'files', {'deferred': True}),
            (entries[0]['value'], 'title', 3), (entries[0]['value'], 'other', 1),
            (rows[8]['data']['message'], 'body', False), (rows[8]['data'], 'record', {}),
            (rows[9]['data'], 'to', ['02']), (rows[10]['data']['message'], 'extra', 'lose'),
            (rows[11]['data']['message'], 'files', []), (rows[13]['data']['message'], 'files', []),
        ] + [(entries[0], 'position', p) for p in (str(MIN - 1), str(MAX + 1), '-2', '-1', '-0',
                                                  '00', '+1', ' 1', '２', 1, False, None)] + [
            (entries[0]['value'], 'resource', v) for v in ('1', '7', '99', 5, '05', '５', None)]
        for i, (obj, key, value) in enumerate(cases):
            with self.subTest(case=i):
                with patch.dict(obj, {key: value}):
                    write(self.old, rows)
                with self.assertRaises(upgrade.Invalid):
                    self.convert()
                self.assertFalse(self.new.exists() or self.log.exists())

    def test_reexport_tampering(self):
        self.convert()
        rows = load(self.new)
        data = {r['id']: r['data'] for r in rows}
        slots = data[8]['attachments']['positioned']
        writing = data[41]['content']
        cases = [
            (rows[0], 'id', 2), (rows[0], 'type', 'Contact'), (rows[1]['sources'][0], 'path', ''),
            (rows[1]['sources'][0], 'original', None), (data[1], 'members', []),
            (data[2]['members'][0], 'role', '新'), (data[3], 'is_self', 1), (data[5], 'blob', ''),
            (data[5]['content']['record'], 'tags', ['a']), (data[6]['entries'][0], 'title', ''),
            (data[7]['content'], 'title', None), (data[7], 'updated', None), (data[7], 'body', TEXT.strip()),
            (data[8], 'body', None), (data[8], 'reads', True), (data[8], 'like_users', ['2', '1']),
            (slots[0], 'position', '-5'), (slots[0], 'value', '5'), (data[9], 'contents', ['41', '6']),
            (data[9], 'contents', ['6', '41', '5', '6']), (data[10], 'attachments', ['6', '5', '6']),
            (data[10], 'attachments', ['6']), (data[10], 'body', '7'), (data[10], 'to', ['1', '2']),
            (data[11], 'contents', positioned('43', '6', '5', '6', start=1)),
            (data[11]['record'], 'tags', ['a']), (data[11], 'is_system', 0), (data[11], 'group', '1'),
            (data[12], 'reply_to', None), (data[12], 'position', '09223372036854775808'),
            (data[13], 'body', '7'), (data[14], 'contents', []), (data[15], 'files', []),
            (rows[-3], 'id', 42), (rows[-3], 'type', 'File'), (rows[-3]['sources'][0], 'id', '11'),
            (rows[-3]['sources'][0], 'path', 'path'), (rows[-3]['sources'][0], 'original', BLOB),
            (rows[-3]['sources'][0], 'name', 'stage'), (rows[-3], 'sources', []),
            (writing['record'], 'tags', ['a']), (writing['record'], 'subjects', ['3']),
            (writing['record'], 'creator', None), (writing['record'], 'created', '2025'),
            (writing, 'title', ''), (writing, 'extra', None), (data[41], 'updated', '2024'),
            (data[42], 'body', TEXT.replace('\r\n', '\n')), (data[43], 'body', BLANK),
        ]
        for i, (obj, key, value) in enumerate(cases):
            with self.subTest(case=i):
                with patch.dict(obj, {key: value}):
                    write(self.export, rows)
                with self.assertRaises(upgrade.Invalid):
                    self.compare()
        for bad in (rows[:-1], rows[::-1], rows + [dict(rows[-1], id=44)]):
            write(self.export, bad)
            with self.assertRaises(upgrade.Invalid):
                self.compare()

    def test_ledger_tampering(self):
        self.convert()
        self.export.write_bytes(self.new.read_bytes())
        log = load(self.log)
        cases = [(log[0], 'type', 'Email'), (log[0], 'body_id', None), (log[0], 'id', True),
                 (log[1], 'files', files()[:-1]), (log[1], 'patch', edits()[2]),
                 (log[2]['files']['positioned'][0]['value'], 'title', '改'),
                 (log[2], 'files', files()), (log[3], 'body_id', 41), (log[3], 'blank', ''),
                 (log[4], 'blank', None), (log[-1], 'blank', ' '), (log[4], 'extra', None)]
        for i, (obj, key, value) in enumerate(cases):
            with self.subTest(case=i):
                with patch.dict(obj, {key: value}):
                    write(self.log, log)
                with self.assertRaises(upgrade.Invalid):
                    self.compare()
        for bad in [log[::-1], log[:-1], log + [None], log + [log[-1]]]:
            write(self.log, bad)
            with self.assertRaises(upgrade.Invalid):
                self.compare()

    def test_coordinated_reassignment_of_identical_text(self):
        self.convert()
        rows, log = load(self.new), load(self.log)
        # Swap every trace of the owners of two otherwise identical Writings.
        # Even a consistent ledger and matching body text cannot authorize this.
        rows[8]['data']['contents'][0], rows[10]['data']['contents'][0] = '43', '41'
        rows[-3]['sources'], rows[-1]['sources'] = rows[-1]['sources'], rows[-3]['sources']
        log[1]['body_id'], log[3]['body_id'] = 43, 41
        write(self.log, log)
        write(self.export, rows)
        with self.assertRaises(upgrade.Invalid):
            self.compare()

    def test_empty_and_boundary(self):
        write(self.old, [])
        self.assertEqual(sum(self.convert().values()), 0)
        write(self.export, [])
        self.assertEqual(sum(self.compare().values()), 0)
        row = fixture()[-1]
        row['id'] = MAX - 1
        row['data']['message'] = message('\x1c', [])
        row['data']['message']['record'] = dict(created=None, creator=None, subjects=[])
        write(self.old, [row])
        new, ledger = self.old.parent / 'boundary', self.old.parent / 'ledger'
        upgrade.run('convert', self.old, new, ledger)
        self.assertEqual(load(new)[-1]['id'], MAX)
        upgrade.run('compare', self.old, new, ledger)

    def test_no_clobber_or_partial_publication(self):
        existing = self.old.read_bytes()
        self.export.symlink_to(self.old)
        for new, log in [(self.old, self.log), (self.new, self.old), (self.export, self.log),
                         (self.new, self.export), (self.new, self.new)]:
            with self.assertRaises(FileExistsError):
                upgrade.run('convert', self.old, new, log)
            self.assertFalse(self.new.exists() or self.log.exists())
        with patch.object(os, 'fsync', side_effect=OSError):
            with self.assertRaises(OSError):
                self.convert()
        self.assertEqual(set(self.old.parent.iterdir()), {self.old, self.export})
        self.assertTrue(self.export.is_symlink())
        self.assertEqual(existing, self.old.read_bytes())
        self.convert()
        for path in [self.new, self.log]:
            self.assertEqual(path.stat().st_mode & 0o777, 0o600)

    def test_late_collision_preserves_other_writer(self):
        link = os.link

        def race(source, dest):
            if dest == self.new:
                self.assertEqual(len(load(self.log)), COUNTS['ledger'])
                with self.new.open('xb') as other:
                    other.write(b'other writer')
            link(source, dest)

        with patch.object(os, 'link', race), self.assertRaises(FileExistsError):
            self.convert()
        self.assertEqual(self.new.read_bytes(), b'other writer')
        self.assertEqual(set(self.old.parent.iterdir()), {self.old, self.new, self.log})

    def test_change_between_passes(self):
        index = upgrade.index_old

        def change(stream, digest):
            result = index(stream, digest)
            self.old.write_bytes(self.old.read_bytes().replace(b'private-synthetic', b'changed'))
            return result

        with patch.object(upgrade, 'index_old', change), self.assertRaisesRegex(upgrade.Invalid, 'changed'):
            self.convert()
        self.assertFalse(self.new.exists() or self.log.exists())

    @unittest.skipUnless(os.getenv('YAPSB_04') and os.getenv('YAPSB_05'),
                         'requires trusted 0.4 and 0.5 executables')
    def test_real_cli_recovery_and_local_snapshot_transition(self):
        import hashlib
        old, new = (Path(os.environ[k]).resolve(strict=True) for k in ('YAPSB_04', 'YAPSB_05'))
        root = self.old.parent.resolve(strict=True)
        work, stage = root / 'work', root / 'stage'
        work.mkdir(mode=0o700)
        stage.mkdir(mode=0o700)

        def run(cli, folder, *args, body=None, reject=False):
            result = subprocess.run([cli, '-C', folder, *args], cwd=root, input=body,
                                    env={'HOME': str(root), 'TMPDIR': str(root)}, capture_output=True)
            self.assertEqual(result.returncode, int(reject), result.stderr)
            return result.stdout

        original = b'abc'
        blob = hashlib.sha256(original).hexdigest() + '.txt'
        inventory = root / 'inventory'
        inventory.write_text(blob + '\n', encoding='utf-8')
        raw = root / 'raw'
        raw.write_bytes(self.old.read_bytes().replace(BLOB.encode(), blob.encode()))
        options = ['--inventory', inventory, '--library-id', 'f' * 32]
        run(old, work, 'restore-jsonl', raw, *options)
        run(old, work, 'put', '-', '--ext', 'txt', body=original)
        run(old, work, 'verify', '--originals')
        run(old, work, 'push')
        self.old.write_bytes(run(old, work, 'export-jsonl'))
        write(self.patch, edits())
        counts = upgrade.run('convert', self.old, self.new, self.log, self.patch)
        run(new, stage, 'restore-jsonl', self.new, *options)
        self.export.write_bytes(run(new, stage, 'export-jsonl'))
        self.assertEqual(upgrade.run('compare', self.old, self.export, self.log, self.patch), counts)
        previous, candidate = work / 'library.sb', stage / 'library.sb'
        for path in (previous, candidate):
            self.assertEqual(path.resolve(strict=True), path)
            self.assertTrue(path.is_file())
        previous.rename(root / 'old.sb')
        candidate.rename(previous)
        run(new, work, 'verify', '--originals')
        run(new, work, 'push', reject=True)
        receipt = json.loads(run(new, work, 'push', '--single-writer', '--upgrade-with', old))
        self.assertTrue(receipt['published'])
        self.assertTrue(Path(receipt['backup_file']).is_file())
        self.assertEqual(json.loads(run(new, work, 'status', '--check'))['state'], 'clean')
        self.assertEqual(run(new, work, 'export-jsonl'), self.export.read_bytes())

    def test_cli_strict_json_and_redaction(self):
        def cli(mode, target, *extra):
            return subprocess.run([sys.executable, '-B', upgrade.__file__, mode, self.old,
                                   target, self.log, *extra], capture_output=True)

        original = self.old.read_bytes()
        for invalid in (b'\n', b'\xff', b'{"private":NaN}', b'{"private":0.1}', b'{"private":',
                        b'{"private":{"id":1,"id":2}}', b'{"private":"\\udfff"}'):
            self.old.write_bytes(original + invalid)
            result = cli('convert', self.new)
            self.assertNotEqual(result.returncode, 0)
            self.assertFalse(result.stdout)
            self.assertNotIn(b'private', result.stderr)
            self.assertNotIn(b'Traceback', result.stderr)
            self.assertFalse(self.new.exists() or self.log.exists())
        self.old.write_bytes(original.replace(b'"creator": "1"', b'"creator": null, "creator": "1"', 1))
        with self.assertRaisesRegex(upgrade.Invalid, 'duplicate JSON key'):
            self.convert()
        self.old.write_bytes(original)
        write(self.patch, edits())
        good = cli('convert', self.new, '--bodies', self.patch)
        self.assertEqual(good.returncode, 0)
        self.assertEqual(good.stderr, b'')
        self.assertEqual(json.loads(good.stdout), dict(COUNTS, ledger=10, patches=4))
        check = cli('compare', self.new, '--bodies', self.patch)
        self.assertEqual(check.returncode, 0)
        self.assertEqual(check.stdout, good.stdout)
        for result in [cli('convert', self.new), cli('compare', self.export),
                       cli('compare', self.new, '--private', self.patch)]:
            self.assertNotEqual(result.returncode, 0)
            self.assertNotIn(b'private', result.stderr)
            self.assertNotIn(b'Traceback', result.stderr)


if __name__ == '__main__':
    unittest.main()
