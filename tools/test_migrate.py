"""Synthetic, offline CLI exercise; no pre-existing workspace required."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import subprocess as sp
import sys
from tempfile import TemporaryDirectory

from migrate import KEYS, ROWS, compare_rows, digest, encode


def packet():
    def entity(kind, key, data):
        return {'type': kind, 'key': key, 'data': data,
                'sources': [{'name': 'stage', 'id': f'demo/stage/{key}'}]}

    sha = hashlib.sha256(b'CUE').hexdigest()
    path = f'blobs/{sha[:2]}/{sha}'
    blob = {'sha256': sha, 'size': 3, 'path': path + '.txt', 'aliases': [path + '.md']}
    file = entity('File', 'cue', {'resource': {'title': '试灯.txt'}, 'blob': sha})
    file['sources'].append({'name': 'stage', 'id': 'demo/stage/copy',
                            'path': '试灯.txt', 'original': sha})
    links = []
    entities = [file, entity('Identity', 'p', {'name': '灯光组'}),
                entity('Chat', 'chat', {'participants': ['@p'], 'name': '纸月剧场',
                                        'messages': {'positioned': links}})]
    positions = [-(1 << 63), *range(-499, 0), (1 << 63) - 1]
    for i, pos in enumerate(positions):
        key = f'm{i}'
        links.append({'position': str(pos), 'value': '@' + key})
        entities.append(entity('ChatMessage', key, {'is_system': False, 'message': {
            'record': {'creator': '@p', 'created': '2024-01-01T00:00:00Z'},
            'body': f'  第 {i} 幕\n蓝灯就绪。\r\n'}}))
    return {'version': 3, 'blobs': [blob], 'entities': entities}, positions


def exercise(root, old, new):
    def run(*args, data=b'', reject=False):
        proc = sp.run(args, input=data, stdout=sp.PIPE, cwd=root, env={'HOME': str(root)})
        assert (proc.returncode != 0) == reject, args
        return proc.stdout

    source = root / 'source'
    source.mkdir()
    db = source / 'snapshot'
    bundle, dest = root / 'bundle', root / 'restored'
    batch, positions = packet()
    run(old, 'init', db)
    run(old, 'import', db, '-', data=encode(batch))
    run(old, 'local', db, '-', data=encode({'type': 'Writing', 'data': {'body': '试灯。'}}))
    before = {p: (digest(p), p.stat().st_mtime_ns) for p in source.iterdir()}
    tool = [sys.executable, '-B', Path(__file__).resolve().with_name('migrate.py')]
    # Synthetic placeholder for the external offline receipt; not read from the database.
    flags = ['--yapkb', old, '--library-id', 'a' * 32, '--sha256']
    command = [*tool, 'export', db, bundle, *flags]
    run(*command, '0' * 64, reject=True)
    run(*tool, 'export', db, source / 'nested', *flags, digest(db), reject=True)
    assert not bundle.exists()
    receipt = json.loads(run(*command, digest(db)))
    assert receipt['counts'] == {'aliases': 1, 'blobs': 1, 'messages': 501, 'sources': 505,
                                 'types': {'Chat': 1, 'ChatMessage': 501, 'File': 1,
                                           'Identity': 1, 'Writing': 1}}
    assert json.loads((bundle / KEYS).read_bytes()) == batch['blobs'][0]
    rows = [json.loads(line) for line in (bundle / ROWS).read_bytes().splitlines()]
    links = rows[2]['data']['messages']['positioned']
    assert links == [{'position': str(pos), 'value': str(i + 4)} for i, pos in enumerate(positions)]
    assert rows[3]['data']['message']['body'] == batch['entities'][3]['data']['message']['body']
    assert rows[-1]['sources'] == []
    run(*command, digest(db), reject=True)
    assert before == {p: (digest(p), p.stat().st_mtime_ns) for p in source.iterdir()}
    dense = {'type': 'Chat', 'data': {'messages': ['3']}}
    sparse = {'type': 'Chat', 'data': {'messages': {'positioned': [{'position': '0', 'value': '3'}]}}}
    compare_rows([encode(sparse)], [encode(dense)])
    for wrong in ([], [encode(dense)] * 2, [encode(sparse).replace(b'"0"', b'"1"')]):
        try:
            compare_rows([encode(sparse)], wrong)
        except ValueError:
            continue
        raise AssertionError('unexpected match')
    if new:
        args = [bundle, dest, '--yapsb', new]
        run(*tool, 'restore', *args)
        run(*tool, 'compare', *args)
        run(*tool, 'restore', *args, reject=True)
        with (dest / KEYS).open('ab') as out:
            out.write(b'\n')
        run(*tool, 'compare', *args, reject=True)


if __name__ == '__main__':
    if not __debug__:
        sys.exit('tests require assertions; disable Python optimization')
    os.umask(0o077)
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--yapkb', type=Path, required=True)
    parser.add_argument('--yapsb', type=Path)
    options = parser.parse_args()
    with TemporaryDirectory() as root:
        exercise(Path(root), options.yapkb.resolve(), options.yapsb and options.yapsb.resolve())
    print('ok (synthetic; negative cases above are expected)')
