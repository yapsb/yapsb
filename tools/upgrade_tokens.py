"""Offline legacy export conversion. No database, storage or network access."""
import argparse
import json
import os
from pathlib import Path
import re
import sys
import tempfile
from itertools import zip_longest

from markdown_it import MarkdownIt


class Invalid(Exception):
    pass


def require(ok, message):
    if not ok:
        raise Invalid(message)


def unique(pairs):
    obj = dict(pairs)
    require(len(obj) == len(pairs), 'duplicate JSON key')
    return obj


def reject_number(_):
    raise Invalid('unexpected non-integer number')


def rows(path, label):
    with path.open('rb') as src:
        for number, line in enumerate(src, 1):
            try:
                row = json.loads(line.decode('utf-8'), object_pairs_hook=unique,
                                 parse_constant=reject_number, parse_float=reject_number)
                require(isinstance(row, dict), 'expected object')
                yield row
            except Invalid as e:
                raise Invalid(f'{label} line {number}: {e}') from None
            except (ValueError, RecursionError):
                raise Invalid(f'{label} line {number}: invalid JSON') from None


HASH = r'[0-9a-f]{64}'
EXT = r'\.[a-z0-9_-]{1,190}'
MAX = 2**63 - 1


def manifest(path):
    mapping = {}
    aliases = 0
    for n, row in enumerate(rows(path, 'manifest'), 1):
        error = f'manifest line {n}: invalid or duplicate entry'
        require(row.keys() == {'sha256', 'size', 'path', 'aliases'}, error)
        h = row['sha256']
        require(isinstance(h, str) and re.fullmatch(HASH, h) and h not in mapping, error)
        require(type(row['size']) is int and 0 <= row['size'] <= MAX, error)
        require(isinstance(row['aliases'], list), error)
        prefix = f'blobs/{h[:2]}/'
        seen = set()
        for key in [row['path'], *row['aliases']]:
            require(isinstance(key, str) and key not in seen, error)
            # A legacy alias may be extensionless. Never use it as a primary.
            require(key == prefix + h or re.fullmatch(prefix + h + EXT, key), error)
            seen.add(key)
        require(row['path'] != prefix + h, error)
        mapping[h] = row['path'][len(prefix):]
        aliases += len(row['aliases'])
    return mapping, aliases


MD = MarkdownIt('commonmark', {'maxNesting': 256}).enable('table')
LITERAL = re.compile('blob:' + HASH + '(?:' + EXT + ')?')


def destinations(body):
    def visit(tokens):
        for t in tokens:
            if t.type == 'link_open':
                yield t.attrGet('href')
            elif t.type == 'image':
                yield t.attrGet('src')
            if t.children:
                yield from visit(t.children)
    return list(visit(MD.parse(body)))


def markdown(body, lookup):
    """Return insertion offsets in the original string, never decoded token offsets."""
    if 'blob:' not in body and '&' not in body and '\\:' not in body:
        return []
    links = destinations(body)
    if not any(url.startswith('blob:') for url in links):
        return []
    # Probe each literal occurrence with a distinct URL. A shared definition can
    # generate many events; text, titles, fenced examples etc. generate none.
    probes = {}

    def mark(match):
        label = f'blob:upgrade-{match.start()}-{match[0][5:]}'
        probes[label] = match
        return label

    marked = destinations(LITERAL.sub(mark, body))
    error = 'ambiguous Markdown; resolve with Rust parser'
    require(len(marked) == len(links), error)
    edits = {}
    expected = []
    for url, probe in zip(links, marked):
        if not url.startswith('blob:'):
            require(url == probe, error)
            expected.append(url)
            continue
        match = probes.get(probe)
        require(match and match[0] == url, error)
        key = url[5:]
        token = lookup(key[:64], 'markdown')
        if len(key) == 64:
            edits[match.end()] = token[64:]
        else:
            require(key == token, 'non-primary Markdown token')
        expected.append('blob:' + token)
    edits = sorted(edits.items())
    require(destinations(insert(body, edits)) == expected, error)
    return edits


def insert(text, edits):
    parts = []
    start = 0
    for end, suffix in edits:
        parts.extend((text[start:end], suffix))
        start = end
    parts.append(text[start:])
    return ''.join(parts)


def undo(text, edits):
    parts = []
    start = shift = 0
    for offset, suffix in edits:
        end = offset + shift
        require(text.startswith(suffix, end), 'wrong Markdown suffix or offset')
        parts.append(text[start:end])
        start = end + len(suffix)
        shift += len(suffix)
    parts.append(text[start:])
    return ''.join(parts)


def entries(data):
    values = data['entries']
    if isinstance(values, list):
        yield from values
        return
    require(isinstance(values, dict) and values.keys() == {'positioned'}
            and isinstance(values['positioned'], list), 'invalid entries')
    prev = -MAX - 2
    for pair in values['positioned']:
        require(isinstance(pair, dict) and pair.keys() == {'position', 'value'}, 'invalid pair')
        pos = pair['position']
        require(isinstance(pos, str) and re.fullmatch(r'-?[0-9]{1,19}', pos)
                and str(int(pos)) == pos and prev < int(pos) <= MAX, 'invalid position')
        prev = int(pos)
        yield pair['value']


def fields(row):
    kind, data = row['type'], row['data']
    require(isinstance(data, dict) and isinstance(row['sources'], list), 'invalid envelope')
    for source in row['sources']:
        if source['original'] is not None:
            yield source, 'original', 'sources'
    if kind == 'File':
        yield data, 'blob', 'files'
    elif kind == 'FileCollection':
        for entry in entries(data):
            yield entry, 'blob', 'entries'
    elif kind == 'Writing':
        yield data, 'body', 'markdown'
    elif kind in ('Email', 'Comment', 'ChatMessage'):
        if data['message']['body'] is not None:
            yield data['message'], 'body', 'markdown'
    else:
        require(kind in ('Identity', 'Contact', 'Publication', 'Chat'), 'unknown type')


def encode(value):
    # Unlike Python equality this distinguishes integers from booleans.
    return json.dumps(value, sort_keys=True, ensure_ascii=False, separators=(',', ':')).encode()


def process(old, keys, output=None, exported=None):
    counts = dict(entities=0, files=0, entries=0, sources=0, markdown=0)
    used = set()

    def lookup(h, category):
        require(h in keys, 'unknown digest')
        used.add(h)
        counts[category] += 1
        return keys[h]

    prev = 0
    compare = exported is not None
    for n, (row, other) in enumerate(zip_longest(rows(old, 'old'), exported or ()), 1):
        try:
            require(row and (not compare or other is not None), 'row count mismatch')
            require(row.keys() == {'id', 'type', 'sources', 'data'} and type(row['id']) is int
                    and prev < row['id'] <= MAX, 'invalid envelope or ID order')
            prev = row['id']
            counts['entities'] += 1
            if compare:
                require(row['type'] == other['type'], 'type mismatch')
                targets = iter(fields(other))
            for obj, field, category in fields(row):
                value = obj[field]
                require(isinstance(value, str), 'expected string')
                if compare:
                    dest, name, group = next(targets)
                    require(group == category and isinstance(dest[name], str), 'field mismatch')
                if category == 'markdown':
                    edits = markdown(value, lookup)
                    if compare:
                        dest[name] = undo(dest[name], edits)
                    else:
                        obj[field] = insert(value, edits)
                else:
                    token = lookup(value, category)
                    if compare:
                        require(dest[name] == token, 'primary token mismatch')
                        dest[name] = dest[name][:64]
                    else:
                        obj[field] = token
            if compare:
                require(next(targets, None) is None and encode(other) == encode(row),
                        're-export differs')
            else:
                output.write(encode(row) + b'\n')
        except Invalid as e:
            raise Invalid(f'entity line {n}: {e}') from None
        except (KeyError, TypeError, ValueError, StopIteration, RecursionError):
            raise Invalid(f'entity line {n}: invalid field or structure') from None
    return dict(counts, referenced=len(used), unreferenced=len(keys) - len(used))


def run(mode, old, index, target):
    keys, aliases = manifest(index)
    if mode == 'convert':
        with tempfile.NamedTemporaryFile(dir=target.parent) as temp:
            counts = process(old, keys, output=temp)
            temp.flush()
            os.fsync(temp.fileno())
            os.link(temp.name, target)  # atomic publication; never replace
    else:
        counts = process(old, keys, exported=rows(target, 're-export'))
    return dict(counts, manifest=len(keys), aliases=aliases)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('mode', choices=('convert', 'compare'))
    parser.add_argument('old', type=Path)
    parser.add_argument('manifest', type=Path)
    parser.add_argument('target', type=Path, metavar='NEW_OR_REEXPORTED')
    args = parser.parse_args()
    try:
        print(json.dumps(run(args.mode, args.old, args.manifest, args.target)))
    except Invalid as e:
        sys.exit(str(e))
    except OSError:
        sys.exit('file operation failed; check inputs, permissions and output collision')
    except Exception:
        sys.exit('conversion or parser failed; inspect offline without logging input')


if __name__ == '__main__':
    main()
