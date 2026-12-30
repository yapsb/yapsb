"""Offline YapSB 0.4 -> 0.5 export-jsonl migration and inverse verification.

Only use frozen, verified exports in a private directory. Never read a database,
fetch originals, interpret Markdown or infer text repairs. Rust validates the
restored library. Both the ledger and any explicit edits are private evidence.
"""
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import sys
import tempfile


LIMIT = 1 << 63
BODY_SOURCE = 'yapsb/0.4/body'
MESSAGES = {'Email', 'Comment', 'ChatMessage'}
FILES = {'File', 'FileCollection'}
# Complete, normalized export fields, NOT import defaults. In particular there
# is no Base here. Check shapes before moving fields so none can be overwritten.
OLD = {
    'Identity': 'namespace value name relation members',
    'Contact': 'name aliases identities birthday relation is_self',
    'File': 'resource blob',
    'FileCollection': 'resource entries',
    'Writing': 'record title tags body updated',
    'Publication': 'record writing files device location reads likes like_users',
    'Email': 'message message_id title to cc bcc reply_to',
    'Comment': 'message publication reply_to',
    'ChatMessage': 'message group position is_system reply_to',
}
NEW = {
    'File': 'content blob',
    'FileCollection': 'content entries',
    'Writing': 'content body updated',
    'Publication': 'record body attachments device location reads likes like_users',
    'Email': 'record body attachments message_id title to cc bcc reply_to',
    'Comment': 'record contents publication reply_to',
    'ChatMessage': 'record contents group position is_system reply_to',
}
# Unicode White_Space as in Rust str::trim (Python also strips U+001C..U+001F).
SPACE = '\t\n\v\f\r \x85\xa0\u1680' + ''.join(map(chr, range(0x2000, 0x200b))) + (
    '\u2028\u2029\u202f\u205f\u3000')


class Invalid(Exception):
    pass


def require(condition, reason):
    if not condition:
        raise Invalid(reason)


def fields(obj, names):
    require(isinstance(obj, dict) and obj.keys() == set(names.split()), 'invalid fields')


def encode(value):
    # For comparisons this distinguishes true from 1 and false from 0.
    return json.dumps(value, ensure_ascii=False, sort_keys=True, separators=(',', ':')).encode()


def unique(pairs):
    result = dict(pairs)
    require(len(result) == len(pairs), 'duplicate JSON key')
    return result


def integer(text):
    require(text[0] != '-' and len(text) <= 19 and int(text) < LIMIT, 'invalid integer')
    return int(text)


def reject(_):
    raise Invalid('invalid number')


def objects(stream, digest=None):
    for line in stream:
        if digest is not None:
            digest.update(line)
        yield json.loads(line.decode('utf-8'), object_pairs_hook=unique, parse_int=integer,
                         parse_float=reject, parse_constant=reject)


def rows(stream, digest=None):
    previous = 0
    for row in objects(stream, digest):
        fields(row, 'id type data sources')
        require(type(row['id']) is int and row['id'] > previous and row['type'] in OLD
                and isinstance(row['sources'], list), 'invalid envelope, type or ID order')
        previous = row['id']
        yield row


def link(value):
    require(isinstance(value, str) and re.fullmatch('[1-9][0-9]{0,18}', value)
            and int(value) < LIMIT, 'invalid link')
    return int(value)


def positions(values):
    if isinstance(values, list):
        return list(enumerate(values))
    fields(values, 'positioned')
    require(isinstance(values['positioned'], list), 'invalid list')
    result = []
    previous = -LIMIT - 1
    for pair in values['positioned']:
        fields(pair, 'position value')
        text = pair['position']
        require(isinstance(text, str) and re.fullmatch('-?[0-9]{1,19}', text)
                and str(int(text)) == text and previous < int(text) < LIMIT,
                'invalid, duplicate or unordered position')
        previous = int(text)
        result.append((previous, pair['value']))
    return result


def check_sources(sources, seen):
    for source in sources:
        fields(source, 'name id path original')
        key = source['name'], source['id']
        require(all(isinstance(s, str) and s and s.strip(SPACE) == s for s in key)
                and (source['path'] is None or isinstance(source['path'], str))
                and (source['original'] is None or re.fullmatch(
                    r'[0-9a-f]{64}\.[a-z0-9_-]{1,190}', source['original'])), 'invalid source')
        require(key not in seen, 'duplicate source key')
        seen.add(key)


def index_old(stream, digest):
    kinds = {}
    seen = set()
    for row in rows(stream, digest):
        kinds[row['id']] = row['type']
        check_sources(row['sources'], seen)
    reserved = {key for name, key in seen if name == BODY_SOURCE}
    return kinds, len(seen), reserved


def nonblank(text):
    return isinstance(text, str) and bool(text.strip(SPACE))


def load_patches(path):
    patches = {}
    if path is not None:
        with path.open('rb') as stream:
            for patch in objects(stream):
                fields(patch, 'id before after')
                number = patch['id']
                require(type(number) is int and number > 0 and number not in patches
                        and nonblank(patch['before']) and nonblank(patch['after'])
                        and patch['before'] != patch['after'], 'invalid or duplicate patch')
                patches[number] = patch
    return patches


def check_old(row, kinds, comparing):
    """Validate moved fields and links. Canonicalize ONLY when comparing old shapes."""
    def target(value, expected):
        require(kinds.get(link(value)) in expected, 'missing or wrong link target')

    def unordered(obj, key, expected=None):
        values = obj[key]
        require(isinstance(values, list), 'invalid set')
        for value in values:
            if key == 'members':
                fields(value, 'identity role')
                target(value['identity'], {'Identity'})
            elif expected:
                target(value, {expected})
            else:
                require(isinstance(value, str), 'invalid token set')
        require(len({encode(v) for v in values}) == len(values), 'duplicate set value')
        if comparing:
            values.sort(key=encode)

    def ordered(obj, key):
        items = positions(obj[key])
        if comparing:
            obj[key] = items
        for _, value in items:
            if key == 'files':
                fields(value, 'resource title')
                require(value['title'] is None or isinstance(value['title'], str), 'invalid title')
                target(value['resource'], FILES)
            elif key == 'entries':
                fields(value, 'title blob')
            else:
                target(value, {'Identity'})
        return len(items)

    kind, data = row['type'], row['data']
    fields(data, OLD[kind])
    if comparing:
        row['sources'].sort(key=encode)
    if kind == 'Identity':
        if data['members'] is not None:
            unordered(data, 'members')
        return
    if kind == 'Contact':
        unordered(data, 'identities', 'Identity')
        unordered(data, 'aliases')
        return
    parent = data
    if kind in FILES:
        parent = data['resource']
        fields(parent, 'record title tags')
        if kind == 'FileCollection':
            ordered(data, 'entries')
    elif kind == 'Writing':
        require(nonblank(data['body']), 'invalid Writing body')
    elif kind == 'Publication':
        if data['writing'] is not None:
            target(data['writing'], {'Writing'})
        require(ordered(data, 'files') or data['writing'], 'empty Publication')
        ordered(data, 'like_users')
    else:
        parent = data['message']
        fields(parent, 'record body files')
        body = parent['body']
        require(body is None or isinstance(body, str), 'invalid message body')
        count = ordered(parent, 'files')
        if kind == 'Email':
            for key in ('to', 'cc', 'bcc'):
                ordered(data, key)
        else:
            require(count or nonblank(body), 'empty message after removing blank body')
            if kind == 'Comment':
                target(data['publication'], {'Publication'})
            else:
                target(data['group'], {'Identity'})
        if data['reply_to'] is not None:
            target(data['reply_to'], {kind})
    if kind in FILES or kind == 'Writing':
        unordered(parent, 'tags')
    record = parent['record']
    fields(record, 'created creator subjects')
    unordered(record, 'subjects', 'Contact')
    if record['creator'] is not None:
        target(record['creator'], {'Identity'})


def convert_row(row, patch, next_id, tail):
    """Rewrite one old owner; spool independent Writings after ALL existing IDs."""
    number, kind, data = row['id'], row['type'], row['data']
    evidence = dict(id=number, type=kind, files=None, body_id=None, blank=None, patch=patch)
    if kind in FILES:
        content = data.pop('resource')
        content['record']['tags'] = content.pop('tags')
        data['content'] = content
    elif kind == 'Writing':
        record = data.pop('record')
        record['tags'] = data.pop('tags')
        data['content'] = dict(record=record, title=data.pop('title'))
        if patch:
            data['body'] = patch['after']
            evidence['body_id'] = number
            return evidence
    elif kind == 'Publication':
        data['record']['tags'] = []
        data['body'] = data.pop('writing')
        files = data.pop('files')
        evidence.update(files=files, body_id=link(data['body']) if data['body'] else None)
        if isinstance(files, list):
            data['attachments'] = [item['resource'] for item in files]
        else:
            data['attachments'] = dict(positioned=[
                dict(position=p['position'], value=p['value']['resource'])
                for p in files['positioned']])
        return evidence
    elif kind in MESSAGES:
        message = data.pop('message')
        record = data['record'] = message['record']
        record['tags'] = []
        evidence['files'] = message['files']
        links = [entry['resource'] for _, entry in positions(message['files'])]
        body = patch['after'] if patch else message['body']
        body_link = None
        if nonblank(body):
            evidence['body_id'] = next_id
            body_link = str(next_id)
            source = dict(name=BODY_SOURCE, id=str(number), path=None, original=None)
            owner = dict(created=record['created'], creator=record['creator'], subjects=[], tags=[])
            writing = dict(content=dict(record=owner, title=None), body=body, updated=None)
            tail.write(encode(dict(id=next_id, type='Writing', sources=[source], data=writing)) + b'\n')
        else:
            evidence['blank'] = body
        if kind == 'Email':
            data.update(body=body_link, attachments=list(dict.fromkeys(links)))
        else:
            data['contents'] = ([body_link] if body_link else []) + links
        return evidence


def read_body(generated, number, owner, record):
    """Decode a re-exported body, including everything not copied back to 0.4."""
    row = next(generated, None)
    require(row and row['id'] == number and row['type'] == 'Writing'
            and row['sources'] == [dict(name=BODY_SOURCE, id=str(owner), path=None, original=None)],
            'invalid independent body ID, type or source')
    data = row['data']
    fields(data, 'content body updated')
    content = data['content']
    fields(content, 'record title')
    expected = dict(created=record['created'], creator=record['creator'], subjects=[], tags=[])
    require(nonblank(data['body']) and data['updated'] is None and content['title'] is None
            and encode(content['record']) == encode(expected), 'invalid independent body')
    return data['body']


def undo_row(row, ledger, generated, patch, next_id):
    """Reconstruct 0.4 from 0.5 and loss evidence; never call the forward mapper."""
    number, kind, data = row['id'], row['type'], row['data']
    if kind in ('Identity', 'Contact'):
        return
    fields(data, NEW[kind])
    if kind in FILES or kind == 'Writing':
        content = data.pop('content')
        fields(content, 'record title')
        content['tags'] = content['record'].pop('tags')
        if kind in FILES:
            data['resource'] = content
            return
        data.update(content)
        if not patch:
            return
    else:
        require(data['record'].pop('tags') == [], 'unexpected new tags')

    evidence = next(ledger, None)
    fields(evidence, 'id type files body_id blank patch')
    require(type(evidence['id']) is int and evidence['id'] == number and evidence['type'] == kind
            and encode(evidence['patch']) == encode(patch), 'wrong ledger owner or patch')
    body_id, blank, files = evidence['body_id'], evidence['blank'], evidence['files']
    require(body_id is None or (type(body_id) is int and body_id > 0), 'invalid ledger body ID')
    if kind == 'Writing':
        require(files is None and blank is None and body_id == number, 'invalid Writing ledger')
        parent = data
    else:
        entries = [(pos, entry['resource']) for pos, entry in positions(files)]
        if kind == 'Publication':
            data['writing'] = data.pop('body')
            require(blank is None and data['writing'] == (str(body_id) if body_id else None)
                    and positions(data.pop('attachments')) == entries, 'publication differs')
            data['files'] = files
            return

        links = [value for _, value in entries]
        body_link = str(body_id) if body_id else None
        if kind == 'Email':
            attachments = data.pop('attachments')
            require(isinstance(attachments, list) and len(set(attachments)) == len(attachments)
                    and set(attachments) == set(links) and data.pop('body') == body_link,
                    'email links differ')
        else:
            contents = positions(data.pop('contents'))
            require(contents and all(i == pos for i, (pos, _) in enumerate(contents)),
                    'invalid contents positions')
            values = [value for _, value in contents]
            if body_link:
                require(values.pop(0) == body_link, 'wrong first content')
            require(values == links, 'message attachments differ')
        parent = data['message'] = dict(record=data.pop('record'), files=files)
        if body_id is None:
            require(blank is None or (isinstance(blank, str) and not nonblank(blank)),
                    'invalid missing body evidence')
            parent['body'] = blank
        else:
            require(blank is None and body_id == next_id, 'wrong body allocation')
            parent['body'] = read_body(generated, body_id, number, parent['record'])
    if patch:
        require(parent['body'] == patch['after'], 'replacement differs')
        parent['body'] = evidence['patch']['before']


def process(stream, patches, *, tail, ledger, output=None, exported=None):
    digest = hashlib.sha256()
    kinds, source_count, reserved = index_old(stream, digest)
    counts = dict(entities=len(kinds), sources=source_count, bodies=0,
                  patches=len(patches), blanks=0, ledger=0)
    comparing = exported is not None
    if comparing:
        # The generated suffix is in owner order. Use a second cursor rather
        # than loading all texts. Bind the skipped prefix to the verified one.
        prefix, checked = hashlib.sha256(), hashlib.sha256()
        for _ in kinds:
            prefix.update(next(tail, b''))
        generated, new_rows, ledger = rows(tail), rows(exported, checked), objects(ledger)
    stream.seek(0)
    second = hashlib.sha256()
    next_id = max(kinds, default=0) + 1
    for row in rows(stream, second):
        number, kind, data = row['id'], row['type'], row['data']
        check_old(row, kinds, comparing)
        patch = patches.pop(number, None)
        if patch:
            require(kind in MESSAGES or kind == 'Writing', 'patch not for a body')
            original = data['body'] if kind == 'Writing' else data['message']['body']
            require(original == patch['before'], 'patch does not match original body')
        body = data['message']['body'] if kind in MESSAGES else None
        has_body = nonblank(body)
        if has_body:
            require(next_id < LIMIT and str(number) not in reserved, 'body ID or source conflict')
        elif body is not None:
            counts['blanks'] += 1
        if kind in MESSAGES or kind == 'Publication' or patch:
            counts['ledger'] += 1
        if comparing:
            other = next(new_rows, None)
            require(other and other['id'] == number and other['type'] == kind, 'wrong owner')
            undo_row(other, ledger, generated, patch, next_id)
            check_old(other, kinds, True)
            require(encode(row) == encode(other), 'reconstructed export differs')
        else:
            evidence = convert_row(row, patch, next_id, tail)
            if evidence:
                ledger.write(encode(evidence) + b'\n')
            output.write(encode(row) + b'\n')
        if has_body:
            counts['bodies'] += 1
            next_id += 1
    require(not patches, 'unused patch')
    require(second.digest() == digest.digest(), 'old export changed during processing')
    if comparing:
        require(prefix.digest() == checked.digest(), 're-export changed during comparison')
        # Distinguish a trailing JSON null from EOF.
        end = object()
        require(next(ledger, end) is end and next(generated, end) is end, 'unexpected rows')
    else:
        tail.seek(0)
        shutil.copyfileobj(tail, output)
    return counts


def run(mode, old, target, ledger, bodies=None):
    require(mode in ('convert', 'compare'), 'invalid mode')
    try:
        patches = load_patches(bodies)
        with old.open('rb') as stream:
            if mode == 'compare':
                with target.open('rb') as exported, target.open('rb') as tail, ledger.open('rb') as log:
                    require(os.path.sameopenfile(exported.fileno(), tail.fileno()), 're-export changed')
                    return process(stream, patches, exported=exported, tail=tail, ledger=log)

            if (os.path.lexists(target) or os.path.lexists(ledger) or
                    (target.name == ledger.name and target.parent.samefile(ledger.parent))):
                raise FileExistsError
            with tempfile.NamedTemporaryFile(dir=target.parent) as output, \
                    tempfile.NamedTemporaryFile(dir=ledger.parent) as log, \
                    tempfile.TemporaryFile(dir=target.parent) as tail:
                counts = process(stream, patches, output=output, tail=tail, ledger=log)
                for temp in (log, output):
                    temp.flush()
                    os.fsync(temp.fileno())
                # Per-file atomic no-replace. Publish NEW last: a late collision
                # may leave a complete ledger, never a NEW without its ledger.
                os.link(log.name, ledger)
                os.link(output.name, target)
                return counts
    except (ValueError, TypeError, KeyError, AttributeError, RecursionError):
        raise Invalid('invalid JSON, field or structure') from None


def main():
    usage = ('usage: upgrade_content.py convert OLD NEW LEDGER [--bodies PATCH]\n'
             '       upgrade_content.py compare OLD REEXPORTED LEDGER [--bodies PATCH]')
    args = sys.argv[1:]
    if args in (['-h'], ['--help']):
        print(usage)
        return
    if (len(args) not in (4, 6) or args[0] not in ('convert', 'compare')
            or (len(args) == 6 and args[4] != '--bodies')):
        sys.exit(usage)
    try:
        patch = Path(args[5]) if len(args) == 6 else None
        print(json.dumps(run(args[0], Path(args[1]), Path(args[2]), Path(args[3]), patch)))
    except Invalid as error:
        sys.exit(str(error))
    except KeyboardInterrupt:
        sys.exit('interrupted; inspect output state before proceeding')
    except OSError:
        sys.exit('file operation failed; check inputs, permissions and output collision')
    except Exception:
        sys.exit('failed; inspect offline without logging input')


if __name__ == '__main__':
    main()
