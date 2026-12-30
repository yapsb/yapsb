"""Synthetic offline tests. Run with python3 -B tools/test_upgrade_identity.py."""
import copy
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

import upgrade_identity as upgrade


BLOB = 'ab' * 32 + '.txt'
MIN, MAX = -(1 << 63), (1 << 63) - 1


def entity(number, kind, **data):
    return dict(id=number, type=kind, sources=[], data=data)


def source(key):
    return dict(name='stage', id=key, path='private-synthetic/path', original=BLOB)


def pair(position, value):
    return dict(position=str(position), value=value)


def positioned(*items):
    return dict(positioned=[pair(i, value) for i, value in enumerate(items)])


def record(author=None):
    return dict(created='2024-01', creator=author, subjects=['12', '11'])


def message(number, author=None, reply=None):
    content = dict(record=record(author), body='合成正文\r\n[组](entity:4)', files=[])
    return entity(number, 'ChatMessage', message=content, is_system=False, reply_to=reply)


def fixture():
    files = [dict(resource='13', title=None), dict(resource='14', title='图')]
    entries = [dict(title='一', blob=BLOB), dict(title='二', blob=BLOB)]
    resource = dict(record=record('1'), title=None, tags=['z', 'a'])
    rows = [
        entity(1, 'Identity', name='同名', namespace=None, value=None, relation='同事'),
        entity(2, 'Identity', name=None, namespace='stage', value='lamp', relation=None),
        message(3, '2', '5'),
        entity(4, 'Chat', name='同名', participants=['2', '1'], messages=dict(positioned=[
            pair(MIN, '3'), pair(-1, '5'), pair(MAX, '6')])),
        message(5, '1'), message(6),
        entity(7, 'Chat', name=None, participants=[], messages=['8', '9']),
        message(8), message(9, reply='8'),
        entity(10, 'Chat', name=None, participants=[], messages=[]),
        entity(11, 'Contact', name='甲', aliases=['y', 'x'], identities=['2', '1'],
               birthday=None, relation=None, is_self=True),
        entity(12, 'Contact', name='乙', aliases=[], identities=[], birthday=None,
               relation=None, is_self=False),
        entity(13, 'File', resource=resource, blob=BLOB),
        entity(14, 'FileCollection', resource=resource, entries=entries),
        entity(15, 'Writing', record=record(), tags=['b', 'a'], title=None,
               body='[正文](entity:4)', updated=None),
        entity(16, 'Publication', record=record(), files=files, writing='15', device=None,
               location=None, likes=2, reads=None, like_users=['1', '2']),
        entity(17, 'Comment', message=dict(record=record(), files=files, body=None),
               publication='16', reply_to=None),
        entity(18, 'Email', message=dict(record=record(), body=None, files=[]),
               message_id=None, title=None, to=['1', '2'], cc=[], bcc=[], reply_to=None),
    ]
    rows[3]['sources'] = [source('c'), source('b')]
    rows[2]['sources'] = [source('m')]
    rows[2]['data']['message']['files'] = files
    return rows


def write(path, rows):
    path.write_bytes(b''.join(json.dumps(row).encode() + b'\n' for row in rows))


class Upgrade(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        root = Path(tmp.name)
        self.old, self.new, self.export = root / 'private-old', root / 'new', root / 'export'
        write(self.old, fixture())

    def convert(self):
        return upgrade.run('convert', self.old, self.new)

    def compare(self):
        return upgrade.run('compare', self.old, self.export)

    def converted(self):
        return [json.loads(line) for line in self.new.read_bytes().splitlines()]

    def cli(self, mode, target):
        return subprocess.run([sys.executable, '-B', upgrade.__file__, mode, self.old, target],
                              capture_output=True)

    def test_mapping_and_inverse(self):
        before = self.old.read_bytes()
        expected = dict(entities=18, sources=3, identities=2, chats=3, members=2, messages=5)
        self.assertEqual(self.convert(), expected)
        self.assertEqual(self.new.stat().st_mode & 0o777, 0o600)
        rows = self.converted()
        old = fixture()
        for i in [0, 1]:
            old[i]['data']['members'] = None
        for i in [3, 6, 9]:
            old[i]['type'] = 'Identity'
            members = [dict(identity=p, role=None) for p in old[i]['data']['participants']]
            old[i]['data'] = dict(name=old[i]['data']['name'], namespace=None, value=None,
                                  relation=None, members=members)
        for i, group, token in [(2, '4', '00000000000000000000'), (4, '4', '09223372036854775807'),
                                (5, '4', '18446744073709551615'), (7, '7', '09223372036854775808'),
                                (8, '7', '09223372036854775809')]:
            old[i]['data'].update(group=group, position=token)
        self.assertEqual(rows, old)
        write(self.export, old)
        with patch.object(upgrade, 'convert_row', side_effect=AssertionError):
            self.assertEqual(self.compare(), expected)
        self.assertEqual(before, self.old.read_bytes())

    def test_sets_and_equivalent_lists_only(self):
        self.convert()
        rows = self.converted()
        rows[3]['sources'].reverse()
        rows[3]['data']['members'].reverse()
        for key in ['aliases', 'identities']:
            rows[10]['data'][key].reverse()
        rows[12]['data']['resource']['tags'].reverse()
        rows[14]['data']['tags'].reverse()
        rows[2]['data']['message']['record']['subjects'].reverse()
        for obj, key in [(rows[2]['data']['message'], 'files'), (rows[13]['data'], 'entries'),
                         (rows[15]['data'], 'files'), (rows[15]['data'], 'like_users'),
                         (rows[16]['data']['message'], 'files'), (rows[17]['data'], 'to'),
                         (rows[17]['data'], 'bcc')]:
            obj[key] = positioned(*obj[key])
        write(self.export, rows)
        self.compare()
        rows[17]['data']['to']['positioned'][1]['position'] = '2'
        write(self.export, rows)
        with self.assertRaises(upgrade.Invalid):
            self.compare()

    def test_old_corruption(self):
        # A legitimate re-export must not mask bad old input in compare mode.
        upgrade.run('convert', self.old, self.export)
        rows = fixture()
        chat = rows[3]['data']
        slots = chat['messages']['positioned']
        msg = rows[2]['data']
        cases = [(rows[0], 'id', i) for i in (True, 0, -1, MAX + 1, '1')] + [
            (rows[1], 'id', 1), (rows[2], 'type', 'Unknown'), (rows[0]['data'], 'members', None),
            (rows[2], 'sources', [source('b')]), (rows[2], 'sources', [source('x')] * 2),
            (chat, 'extra', 'lost'), (chat, 'participants', ['1', '1', '2']),
            (chat, 'participants', ['1', '2', '4']), (chat, 'participants', ['1', '2', '99']),
            (chat, 'participants', ['1']), (chat, 'messages', []), (chat, 'messages', ['3'] * 3),
            (chat, 'messages', dict(deferred=True)), (chat, 'messages', ['3', '5', '6', '8']),
            (chat, 'messages', ['3', '5', '6', '99']), (slots[0], 'extra', None),
            (msg, 'group', '4'), (msg, 'position', None), (msg, 'reply_to', '8'),
            (msg, 'reply_to', '99'), (msg['message']['record'], 'creator', '7'),
            (rows[4]['data']['message'], 'body', None), (msg['message'], 'body', False),
            (rows[13]['data'], 'entries', dict(positioned=[pair(0, {}), pair(0, {})])),
        ] + [(slots[0], 'position', p) for p in (str(MIN - 1), str(MAX + 1), '-1', '-0', '00',
                                                   '+1', ' 1', '２', 1, False, None)] + [
            (slots[0], 'value', v) for v in ('03', '-1', '0', str(MAX + 1), '３', '4', 3, None)]
        for i, (obj, key, bad) in enumerate(cases):
            with self.subTest(case=i):
                saved = obj.copy()
                obj[key] = bad
                write(self.old, rows)
                obj.clear()
                obj.update(saved)
                with self.assertRaises(upgrade.Invalid):
                    self.convert()
                self.assertFalse(self.new.exists())
                with self.assertRaises(upgrade.Invalid):
                    self.compare()

    def test_reexport_corruption(self):
        self.convert()
        rows = self.converted()
        group, msg = rows[3]['data'], rows[2]['data']
        who = group['members'][0]
        cases = [(rows[0], 'id', 2), (rows[-1], 'id', 19), (rows[3], 'type', 'Chat'),
                 (rows[0]['data'], 'members', []), (rows[0]['data'], 'relation', None),
                 (rows[3]['sources'][0], 'original', None), (rows[3]['sources'][0], 'path', ''),
                 (rows[3], 'sources', [source('c')] * 2), (group, 'name', None),
                 (group, 'namespace', 'stage'), (group, 'value', 'a'), (group, 'relation', 'b'),
                 (group, 'members', None), (group, 'members', [who, who]), (who, 'role', ''),
                 (who, 'identity', '1'), (who, 'extra', None), (msg, 'reply_to', '6'),
                 (msg, 'is_system', 0), (msg['message'], 'body', '合成正文\n[组](entity:4)'),
                 (msg['message']['record'], 'creator', '1'), (rows[14]['data'], 'body', '文'),
                 (rows[15]['data'], 'like_users', ['2', '1']), (rows[10]['data'], 'is_self', 1),
                 (rows[13]['data']['entries'][0], 'blob', 'cd' * 32 + '.txt')]
        cases += [(msg, 'position', token) for token in ('0', '0' * 21, '０' * 20,
                  '18446744073709551616', '09223372036854775807', '0' * 19 + '1', 0, None)]
        cases += [(msg, 'group', g) for g in ('04', '0', '7', '1', str(MAX + 1), 4, None)]
        for i, (obj, key, bad) in enumerate(cases):
            with self.subTest(case=i):
                saved = obj.copy()
                obj[key] = bad
                write(self.export, rows)
                obj.clear()
                obj.update(saved)
                with self.assertRaises(upgrade.Invalid):
                    self.compare()
        missing = copy.deepcopy(rows)
        del missing[3]['data']['members'][0]['role']
        for bad in [rows[:-1], rows + [rows[-1]], rows[::-1], missing]:
            write(self.export, bad)
            with self.assertRaises(upgrade.Invalid):
                self.compare()

    def test_sparse_ids_and_empty(self):
        rows = [message(17), entity(MAX, 'Chat', name=None, participants=[], messages=['17'])]
        rows[0]['data']['message']['record']['subjects'] = []
        rows[0]['data']['message']['body'] = '一'
        write(self.old, rows)
        self.convert()
        self.assertEqual(self.converted()[0]['data']['group'], str(MAX))
        upgrade.run('compare', self.old, self.new)
        write(self.old, [])
        self.assertEqual(upgrade.run('convert', self.old, self.export)['entities'], 0)
        self.compare()

    def test_cli_and_strict_json(self):
        good = self.cli('convert', self.export)
        self.assertEqual(good.returncode, 0)
        self.assertEqual(good.stderr, b'')
        self.assertTrue(all(type(n) is int for n in json.loads(good.stdout).values()))
        self.assertEqual(self.cli('compare', self.export).stdout, good.stdout)
        original = self.old.read_bytes()
        for bad in [b'\n', b'\xff', b'{"private":NaN}', b'{"private":1.0}',
                    b'{"private":{"a":0,"a":1}}', b'{"private":']:
            self.old.write_bytes(original + bad)
            result = self.cli('convert', self.new)
            self.assertNotEqual(result.returncode, 0)
            self.assertFalse(result.stdout)
            self.assertNotIn(b'private', result.stderr)
            self.assertNotIn(b'Traceback', result.stderr)
            self.assertFalse(self.new.exists())
        self.old.write_bytes(original.replace(
            b'"creator": "2"', b'"creator": null, "creator": "2"', 1))
        with self.assertRaisesRegex(upgrade.Invalid, 'duplicate JSON key'):
            self.convert()
        self.old.write_bytes(original.replace(b'"lamp"', b'"\\udfff"'))
        with self.assertRaises(upgrade.Invalid):
            self.convert()

    def test_change_between_passes(self):
        upgrade.run('convert', self.old, self.export)
        index = upgrade.index_messages

        def change_input(stream, reverse, digest):
            owners = index(stream, reverse, digest)
            path = self.export if reverse else self.old
            # Change only information discarded in pass two, so a mixed read
            # would silently succeed without the digest check.
            if reverse:
                path.write_bytes(path.read_bytes().replace(b'"group":"4"', b'"group":"7"'))
            else:
                path.write_bytes(path.read_bytes().replace(b'"8", "9"', b'"9", "8"'))
            return owners

        with patch.object(upgrade, 'index_messages', change_input):
            with self.assertRaisesRegex(upgrade.Invalid, 'changed'):
                self.compare()
            with self.assertRaisesRegex(upgrade.Invalid, 'changed'):
                self.convert()
        self.assertFalse(self.new.exists())

    def test_no_clobber(self):
        self.new.write_bytes(b'preserve')
        before = self.old.read_bytes()
        self.export.symlink_to(self.old)
        for dest in (self.new, self.old, self.export):
            with self.assertRaises(FileExistsError):
                upgrade.run('convert', self.old, dest)
        self.assertEqual(self.old.read_bytes(), before)
        self.assertEqual(self.new.read_bytes(), b'preserve')
        self.assertTrue(self.export.is_symlink())

    @unittest.skipUnless(os.getenv('YAPSB_03') and os.getenv('YAPSB_04'),
                         'requires trusted old and new CLIs')
    def test_cross_version_local_publication(self):
        old, new = (Path(os.environ[k]).resolve(strict=True) for k in ('YAPSB_03', 'YAPSB_04'))
        root = self.old.parent.resolve(strict=True)
        work, stage = root / 'work', root / 'stage'

        def run(cli, directory, *args, body=None, reject=False):
            proc = subprocess.run([cli, '-C', directory, *args], input=body, capture_output=True,
                                  cwd=root, env={'HOME': str(root), 'TMPDIR': str(root)})
            self.assertEqual(proc.returncode, int(reject), proc.stderr)
            return proc.stdout

        library = json.loads(run(old, work, 'init'))['library_id']
        package = dict(version=3, entities=[
            dict(key='c', type='Chat', sources=[dict(name='stage', id='c')],
                 data=dict(messages=dict(positioned=[pair(-9, '@m')]))),
            dict(key='m', type='ChatMessage', sources=[dict(name='stage', id='m')],
                 data=dict(message=dict(body='synthetic')))])
        run(old, work, 'import', '-', body=json.dumps(package).encode())
        run(old, work, 'push')
        exported = root / 'frozen'
        exported.write_bytes(run(old, work, 'export-jsonl'))
        upgrade.run('convert', exported, self.new)
        stage.mkdir(mode=0o700)
        inventory = root / 'empty-inventory'
        inventory.touch()
        run(new, stage, 'restore-jsonl', self.new, '--library-id', library, '--inventory', inventory)
        self.export.write_bytes(run(new, stage, 'export-jsonl'))
        upgrade.run('compare', exported, self.export)
        previous, replacement = work / 'library.sb', stage / 'library.sb'
        for path in (previous, replacement):
            self.assertEqual(path.resolve(strict=True), path)
            self.assertTrue(path.is_file())
        previous.rename(root / 'rollback.sb')
        replacement.rename(previous)
        run(new, work, 'push', reject=True)  # normal publish fails closed
        result = json.loads(run(new, work, 'push', '--single-writer', '--upgrade-with', old))
        self.assertTrue(result['published'])
        self.assertTrue(Path(result['backup_file']).is_file())
        self.assertEqual(json.loads(run(new, work, 'status', '--check'))['state'], 'clean')
        self.assertFalse(json.loads(run(new, work, 'push'))['published'])


if __name__ == '__main__':
    unittest.main()
