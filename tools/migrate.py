#!/usr/bin/env python3
"""Offline transition between trusted, isolated CLI workspaces. See docs/migration.md."""
import argparse
import hashlib
import json
import os
import re
import subprocess as sp
import sys
import tempfile
from collections import Counter
from contextlib import contextmanager
from itertools import zip_longest
from pathlib import Path

ROWS = 'entities.jsonl'
KEYS = 'legacy-keys.jsonl'
RECEIPT = 'receipt.json'


def require(condition, reason):
    if not condition:
        raise ValueError(reason)


def regular(path):
    require(not path.is_symlink() and path.is_file() and path.stat().st_nlink == 1,
            'expected an independent regular file')
    return path


def digest(path):
    h = hashlib.sha256()
    with regular(path).open('rb') as f:
        for part in iter(lambda: f.read(1 << 20), b''):
            h.update(part)
    return h.hexdigest()


def encode(value):
    return (json.dumps(value, ensure_ascii=False, sort_keys=True, separators=(',', ':'),
                       allow_nan=False) + '\n').encode()


def decode(raw):
    def unique(pairs):
        obj = dict(pairs)
        require(len(obj) == len(pairs), 'duplicate JSON key')
        return obj
    return json.loads(raw.decode(), object_pairs_hook=unique)


class Cli:
    def __init__(self, binary, directory):
        self.binary = binary.resolve(strict=True)
        self.options = dict(cwd=directory, env={'HOME': str(directory), 'TMPDIR': str(directory)},
                            stderr=sp.DEVNULL)

    def run(self, *args, stdin=sp.DEVNULL, stdout=sp.PIPE):
        return sp.run([self.binary, *args], check=True, stdin=stdin, stdout=stdout,
                      **self.options).stdout

    @contextmanager
    def lines(self, *args, stdin=sp.DEVNULL):
        with sp.Popen([self.binary, *args], stdin=stdin, stdout=sp.PIPE, **self.options) as proc:
            try:
                yield proc.stdout
            except BaseException:
                proc.kill()
                raise
            require(proc.wait() == 0, 'CLI stream failed; partial output is invalid')


def messages(old, db, owner):
    links = []
    after = []
    previous = -(1 << 63) - 1
    while True:
        page = decode(old.run('messages', db, str(owner), '--limit', '500', *after))
        require(page['chat_id'] == owner, 'wrong chat owner')
        for item in page['items']:
            pos, entity = item['position'], item['entity']
            n = int(pos)
            require(str(n) == pos and previous < n < 1 << 63, 'invalid chat position')
            require(entity['type'] == 'ChatMessage' and type(entity['id']) is int
                    and entity['id'] > 0, 'invalid message link')
            links.append({'position': pos, 'value': str(entity['id'])})
            previous = n
        cursor = page['next_after']
        if cursor is None:
            return {'positioned': links}
        require(page['items'] and cursor == str(previous), 'invalid chat cursor')
        after = [f'--after={cursor}']


def export_rows(old, db, bundle):
    types = Counter()
    links = sources = previous = 0
    # Use a pair of independent cursors; neither command can block the other's pipe.
    with tempfile.NamedTemporaryFile(dir=bundle) as ids, (bundle / ROWS).open('xb') as out:
        old.run('list', db, stdout=ids)
        ids.seek(0)
        with open(ids.name, 'rb') as expected, old.lines('get', '--db', db, '-', stdin=ids) as rows:
            for key, raw in zip_longest(expected, rows):
                require(key and raw, 'list/get length mismatch')
                row = decode(raw)
                require(set(row) == {'id', 'type', 'sources', 'data'} and type(row['id']) is int
                        and previous < row['id'] == int(key), 'unexpected get record or ID')
                previous = row['id']
                sources += len(row['sources'])
                types[row['type']] += 1
                if row['type'] == 'Chat':
                    require(row['data']['messages'] == {'deferred': True}, 'unexpected chat format')
                    items = messages(old, db, previous)
                    row['data']['messages'] = items
                    links += len(items['positioned'])
                out.write(encode(row))
    require(links == types['ChatMessage'], 'message count does not match chat links')
    return {'types': types, 'sources': sources, 'messages': links}


def export(args):
    db = regular(args.snapshot.absolute())
    lock = regular(db.parent / '.yapkb.lock')
    require(db != lock and lock.stat().st_size == 0 and set(db.parent.iterdir()) == {db, lock},
            'snapshot directory must contain only a standalone database and empty .yapkb.lock')
    require(re.fullmatch('[0-9a-f]{32}', args.library_id), 'invalid library ID')
    require(digest(db) == args.sha256, 'snapshot hash mismatch')
    bundle = args.bundle.absolute()
    require(not bundle.resolve().is_relative_to(db.parent.resolve()), 'output inside snapshot')
    bundle.mkdir(mode=0o700)
    old = Cli(args.yapkb, bundle)
    require(old.run('verify', db).strip() == b'ok', 'legacy verification failed')
    counts = export_rows(old, db, bundle)
    with (bundle / KEYS).open('xb') as out:
        old.run('blobs', '--db', db, stdout=out)
    counts['blobs'] = counts['aliases'] = 0
    with (bundle / KEYS).open('rb') as src:
        for raw in src:
            blob = decode(raw)
            require(set(blob) == {'sha256', 'size', 'path', 'aliases'}, 'unexpected blob format')
            counts['blobs'] += 1
            counts['aliases'] += len(blob['aliases'])
    require(digest(db) == args.sha256, 'source changed during export')
    receipt = {'library_id': args.library_id, 'snapshot_sha256': args.sha256, 'counts': counts,
               'sha256': {name: digest(bundle / name) for name in (ROWS, KEYS)}}
    with (bundle / RECEIPT).open('xb') as out:
        out.write(encode(receipt))
    return receipt


def compare_rows(expected, actual):
    for number, (left, right) in enumerate(zip_longest(expected, actual), 1):
        require(left and right, f'entity count differs at line {number}')
        row = decode(right)
        # A fully dense List serializes as an array, including the empty list.
        if row['type'] == 'Chat' and isinstance(row['data']['messages'], list):
            row['data']['messages'] = {'positioned': [
                {'position': str(i), 'value': value}
                for i, value in enumerate(row['data']['messages'])]}
        require(left == encode(row), f'entity differs at line {number}')


def target(args):
    bundle, dest = args.bundle.absolute(), args.target.absolute()
    receipt = decode(regular(bundle / RECEIPT).read_bytes())
    ident = receipt['library_id']
    require(re.fullmatch('[0-9a-f]{32}', ident), 'invalid library ID')
    for name in (ROWS, KEYS):
        require(digest(bundle / name) == receipt['sha256'][name], 'bundle hash mismatch')
    require(not dest.resolve().is_relative_to(bundle.resolve()), 'target inside bundle')
    new = Cli(args.yapsb, dest)
    if args.command == 'restore':
        dest.mkdir(mode=0o700)
        with (bundle / ROWS).open('rb') as src:
            new.run('-C', dest, 'restore-jsonl', '-', '--library-id', ident,
                    '--legacy-manifest', bundle / KEYS, stdin=src, stdout=sp.DEVNULL)
    require(not dest.is_symlink() and digest(dest / KEYS) == receipt['sha256'][KEYS],
            'legacy manifest differs')
    require(decode(new.run('-C', dest, 'status'))['library_id'] == ident, 'library ID differs')
    with (bundle / ROWS).open('rb') as src, new.lines('-C', dest, 'export-jsonl') as rows:
        compare_rows(src, rows)
    return receipt


def main():
    os.umask(0o077)
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest='command', required=True)
    old = commands.add_parser('export', help='export a frozen standalone YapKB database')
    old.add_argument('snapshot', type=Path)
    old.add_argument('bundle', type=Path)
    old.add_argument('--yapkb', type=Path, required=True)
    old.add_argument('--library-id', required=True, help='from a trusted matching offline receipt')
    old.add_argument('--sha256', required=True, help='expected digest of uncompressed snapshot')
    for command in ('restore', 'compare'):
        new = commands.add_parser(command, help='restore and compare' if command == 'restore'
                                  else 'compare an existing isolated target')
        new.add_argument('bundle', type=Path)
        new.add_argument('target', type=Path)
        new.add_argument('--yapsb', type=Path, required=True)
    args = parser.parse_args()
    try:
        result = export(args) if args.command == 'export' else target(args)
    except sp.CalledProcessError as e:
        sys.exit(f'CLI {e.cmd[1] if e.cmd[1] != "-C" else e.cmd[3]} failed ({e.returncode}); stop')
    except (OSError, KeyError, TypeError, UnicodeError, json.JSONDecodeError) as e:
        sys.exit(f'{args.command}: invalid input or I/O failure ({type(e).__name__}); stop')
    except ValueError as e:
        sys.exit(f'{args.command}: {e}; stop')
    print(json.dumps(result, sort_keys=True))


if __name__ == '__main__':
    main()
