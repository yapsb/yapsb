"""Offline YapSB 0.3 -> 0.4 export-jsonl conversion and inverse verification."""
import hashlib
import json
import os
from pathlib import Path
import re
import sys
import tempfile


BIAS = 1 << 63
KINDS = {'Identity', 'Contact', 'File', 'FileCollection', 'Writing', 'Publication',
         'Comment', 'Email', 'Chat', 'ChatMessage'}
IDENTITY = {'namespace', 'value', 'name', 'relation'}


class Invalid(Exception):
    pass


def require(ok, reason):
    if not ok:
        raise Invalid(reason)


def unique(pairs):
    obj = dict(pairs)
    require(len(obj) == len(pairs), 'duplicate JSON key')
    return obj


def reject_number(_):
    raise Invalid('invalid number')


def unsigned(text):
    require(text[0] != '-' and len(text) <= 19 and int(text) < BIAS, 'invalid integer')
    return int(text)


def encode(value):
    # Byte comparison also distinguishes false from 0, and true from 1.
    return json.dumps(value, sort_keys=True, ensure_ascii=False, separators=(',', ':')).encode()


def rows(stream, digest=None):
    previous = 0
    for line in stream:
        if digest is not None:
            digest.update(line)
        row = json.loads(line.decode('utf-8'), object_pairs_hook=unique, parse_int=unsigned,
                         parse_float=reject_number, parse_constant=reject_number)
        require(isinstance(row, dict) and row.keys() == {'id', 'type', 'data', 'sources'}
                and type(row['id']) is int and row['id'] > previous and row['type'] in KINDS
                and isinstance(row['data'], dict) and isinstance(row['sources'], list),
                'invalid envelope, type or ID order')
        previous = row['id']
        yield row


def link(text):
    require(isinstance(text, str) and re.fullmatch('[1-9][0-9]{0,18}', text)
            and int(text) < BIAS, 'invalid link ID')
    return int(text)


def positions(values):
    if isinstance(values, list):
        yield from enumerate(values)
        return
    require(isinstance(values, dict) and values.keys() == {'positioned'}
            and isinstance(values['positioned'], list), 'invalid list')
    previous = -BIAS - 1
    for pair in values['positioned']:
        require(isinstance(pair, dict) and pair.keys() == {'position', 'value'}, 'invalid pair')
        text = pair['position']
        require(isinstance(text, str) and re.fullmatch('-?[0-9]{1,19}', text)
                and str(int(text)) == text and previous < int(text) < BIAS,
                'invalid, duplicate or unordered position')
        previous = int(text)
        yield previous, pair['value']


def index_messages(stream, reverse, digest):
    """Only index links, not bodies. In compare mode read the re-export, NOT the old chats."""
    owners = {}
    for row in rows(stream, digest):
        data = row['data']
        if reverse:
            require(row['type'] != 'Chat', 'unexpected Chat in re-export')
            if row['type'] == 'ChatMessage':
                token = data['position']
                require(isinstance(token, str) and re.fullmatch('[0-9]{20}', token)
                        and int(token) < (1 << 64), 'invalid position token')
                owners[row['id']] = link(data['group']), int(token) - BIAS
        elif row['type'] == 'Chat':
            for position, value in positions(data['messages']):
                message = link(value)
                require(message not in owners, 'multiple positions for a message')
                owners[message] = row['id'], position
    return owners


def convert_row(row, owners):
    data = row['data']
    if row['type'] == 'Chat':
        row['type'] = 'Identity'
        data.pop('messages')
        data.update(namespace=None, value=None, relation=None, members=[
            dict(identity=person, role=None) for person in data.pop('participants')])
    elif row['type'] == 'Identity':
        data['members'] = None
    elif row['type'] == 'ChatMessage':
        group, position = owners[row['id']]
        data.update(group=str(group), position=f'{position + BIAS:020d}')


def undo_row(row):
    """Recover the old row except the list already represented in the reverse index."""
    data = row['data']
    if row['type'] == 'Identity':
        require(data.keys() == IDENTITY | {'members'}, 'invalid new Identity fields')
        members = data.pop('members')
        if members is not None:
            require(isinstance(members, list) and all(data[k] is None for k in
                    ('namespace', 'value', 'relation')), 'invalid migrated group')
            participants = []
            for item in members:
                require(isinstance(item, dict) and item.keys() == {'identity', 'role'}
                        and item['role'] is None, 'invalid migrated member')
                participants.append(item['identity'])
            row['type'] = 'Chat'
            row['data'] = dict(name=data['name'], participants=participants)
    elif row['type'] == 'ChatMessage':
        data.pop('group')
        data.pop('position')


def collections(row, comparing):
    """Validate collection encodings; normalize only for comparison, never for output."""
    def unordered(values):
        require(isinstance(values, list) and all(isinstance(v, str) for v in values)
                and len(set(values)) == len(values), 'invalid or duplicate set value')
        if comparing:
            values.sort()

    def ordered(obj, key):
        if comparing:
            obj[key] = list(positions(obj[key]))
        elif not isinstance(obj[key], list):
            for _ in positions(obj[key]):
                pass

    if comparing:
        row['sources'].sort(key=encode)
    kind, data = row['type'], row['data']
    if kind == 'Contact':
        unordered(data['aliases'])
        unordered(data['identities'])
    elif kind == 'Chat':
        unordered(data['participants'])
    elif kind != 'Identity':
        parent = data
        if kind in ('File', 'FileCollection'):
            parent = data['resource']
            if kind == 'FileCollection':
                ordered(data, 'entries')
        elif kind in ('Email', 'Comment', 'ChatMessage'):
            parent = data['message']
            if kind == 'Email':
                for key in ('to', 'cc', 'bcc'):
                    ordered(data, key)
        if kind in ('File', 'FileCollection', 'Writing'):
            unordered(parent['tags'])
        else:
            ordered(parent, 'files')
        if kind == 'Publication':
            ordered(data, 'like_users')
        unordered(parent['record']['subjects'])


def token(value):
    return isinstance(value, str) and value and value.strip() == value


def check_sources(sources, seen):
    for source in sources:
        require(isinstance(source, dict) and source.keys() == {'name', 'id', 'path', 'original'}
                and token(source['name']) and token(source['id'])
                and (source['path'] is None or isinstance(source['path'], str))
                and (source['original'] is None or re.fullmatch(
                    r'[0-9a-f]{64}\.[a-z0-9_-]{1,190}', source['original'])), 'invalid source')
        key = source['name'], source['id']
        require(key not in seen, 'duplicate source key')
        seen.add(key)


def process(old, owners, *, output=None, exported=None):
    comparing = exported is not None
    counts = dict(entities=0, sources=0, identities=0, chats=0, members=0, messages=0)
    people, members, authors, sources = set(), set(), set(), set()
    matched = 0
    for row in old:
        number, kind, data = row['id'], row['type'], row['data']
        counts['entities'] += 1
        check_sources(row['sources'], sources)
        collections(row, comparing)
        if kind == 'Identity':
            require(data.keys() == IDENTITY and all(v is None or token(v) for v in data.values())
                    and (data['namespace'] is None) == (data['value'] is None)
                    and (data['namespace'] or data['name']), 'invalid old Identity')
            people.add(number)
        elif kind == 'Chat':
            require(data.keys() == {'name', 'participants', 'messages'}
                    and (data['name'] is None or token(data['name'])), 'invalid old Chat')
            counts['chats'] += 1
            members.update((number, link(p)) for p in data['participants'])
            if comparing:
                # Distinct (chat, position) keys must each match one decoded message.
                # Equal cardinality then excludes extra, missing and duplicated slots.
                for pos, value in positions(data.pop('messages')):
                    require(owners.get(link(value)) == (number, pos), 'message position differs')
                    matched += 1
        elif kind == 'ChatMessage':
            message = data['message']
            require(data.keys() == {'message', 'is_system', 'reply_to'}
                    and message.keys() == {'record', 'body', 'files'}
                    and message['record'].keys() == {'creator', 'created', 'subjects'}
                    and (message['body'] is None or isinstance(message['body'], str))
                    and (data['is_system'] is None or type(data['is_system']) is bool),
                    'invalid old ChatMessage')
            require(message['body'] is not None or next(positions(message['files']), None),
                    'message without content')
            require(number in owners, 'message without a position')
            group, _ = owners[number]
            creator = message['record']['creator']
            if creator is not None:
                authors.add((group, link(creator)))
            if data['reply_to'] is not None:
                reply = link(data['reply_to'])
                require(reply in owners and owners[reply][0] == group, 'missing or cross-chat reply')
            counts['messages'] += 1
        if comparing:
            other = next(exported, None)
            require(other is not None, 'missing re-export row')
            undo_row(other)
            collections(other, True)
            require(encode(row) == encode(other), 're-export differs')
        else:
            convert_row(row, owners)
            output.write(encode(row) + b'\n')
    require(len(owners) == counts['messages'], 'invalid message target')
    if comparing:
        require(next(exported, None) is None and matched == len(owners), 'extra row or position')
    require(all(person in people for _, person in members), 'member is not an old Identity')
    require(authors <= members, 'creator is not a participant')
    counts.update(identities=len(people), members=len(members), sources=len(sources))
    return counts


def run(mode, old, target):
    require(mode in ('convert', 'compare'), 'invalid mode')
    comparing = mode == 'compare'
    before, after = hashlib.sha256(), hashlib.sha256()
    try:
        with (target if comparing else old).open('rb') as indexed:
            owners = index_messages(indexed, comparing, before)
            indexed.seek(0)
            second = rows(indexed, after)
            if comparing:
                with old.open('rb') as src:
                    counts = process(rows(src), owners, exported=second)
                require(before.digest() == after.digest(), 're-export changed during comparison')
            else:
                with tempfile.NamedTemporaryFile(dir=target.parent) as temp:
                    counts = process(second, owners, output=temp)
                    require(before.digest() == after.digest(), 'input changed during conversion')
                    temp.flush()
                    os.fsync(temp.fileno())
                    os.link(temp.name, target)  # publish atomically, never replace
            return counts
    except (ValueError, TypeError, KeyError, AttributeError, RecursionError):
        raise Invalid('invalid JSON, field or structure') from None


def main():
    usage = 'usage: upgrade_identity.py convert OLD NEW | compare OLD REEXPORTED'
    if sys.argv[1:] in (['-h'], ['--help']):
        print(usage)
        return
    if len(sys.argv) != 4 or sys.argv[1] not in ('convert', 'compare'):
        sys.exit(usage)
    try:
        print(json.dumps(run(sys.argv[1], Path(sys.argv[2]), Path(sys.argv[3]))))
    except Invalid as error:
        sys.exit(str(error))
    except OSError:
        sys.exit('file operation failed; check inputs, permissions and output collision')
    except Exception:
        sys.exit('failed; inspect offline without logging input')


if __name__ == '__main__':
    main()
