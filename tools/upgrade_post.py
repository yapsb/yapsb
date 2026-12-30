"""Offline YapSB 0.5 -> 0.6 export-jsonl conversion and inverse verification.

Only use verified exports in a private directory. No database access, Markdown
rewriting or inference of attachment roles. Rust still validates the library.
"""
from graphlib import CycleError, TopologicalSorter
import hashlib
import json
import os
from pathlib import Path
import re
import sys
import tempfile

if __package__:
    from . import upgrade_content as wire
else:
    import upgrade_content as wire


Invalid, require, fields = wire.Invalid, wire.require, wire.fields
encode, link, positions = wire.encode, wire.link, wire.positions
# The preceding migration lists the unchanged Identity and Contact only in OLD.
OLD = {**wire.OLD, **wire.NEW}
NEW = {k: v for k, v in OLD.items() if k not in ('Publication', 'Comment')}
NEW['Post'] = OLD['Publication'] + ' reply_to'
CONTENT = {'Writing', 'File', 'FileCollection'}


def rows(stream, shapes, digest):
    previous = 0
    for row in wire.objects(stream, digest):
        fields(row, 'id type sources data')
        require(type(row['id']) is int and row['id'] > previous and row['type'] in shapes
                and isinstance(row['sources'], list), 'invalid envelope, type or ID order')
        fields(row['data'], shapes[row['type']])
        previous = row['id']
        yield row


def check_cycles(graph, reason):
    # prepare() checks all connected components without recursive traversal.
    try:
        TopologicalSorter(graph).prepare()
    except CycleError:
        raise Invalid(reason) from None


def index_old(stream, digest):
    """Retain IDs and edges, not texts. Validate the two old Comment links separately."""
    kinds, comments, groups, chats = {}, {}, {}, {}
    seen, slots = set(), set()
    for row in rows(stream, OLD, digest):
        number, kind, data = row['id'], row['type'], row['data']
        kinds[number] = kind
        wire.check_sources(row['sources'], seen)
        if kind == 'Comment':
            to = data['reply_to']
            comments[number] = link(data['publication']), None if to is None else link(to)
        elif kind == 'Identity' and data['members'] is not None:
            groups[number] = {link(m['identity']) for m in data['members']}
        elif kind == 'ChatMessage':
            group = chats[number] = link(data['group'])
            token = data['position']
            require(isinstance(token, str) and re.fullmatch('[0-9]{20}', token)
                    and int(token) < (1 << 64) and (group, token) not in slots,
                    'invalid or duplicate message position')
            slots.add((group, token))

    source_count = len(seen)
    del seen, slots  # release the uniqueness indexes before building the graphs
    for publication, to in comments.values():
        require(kinds.get(publication) == 'Publication', 'invalid Comment publication')
        if to is not None:
            require(to in comments and comments[to][0] == publication,
                    'missing or cross-publication Comment reply')
    check_cycles({n: [to] for n, (_, to) in comments.items() if to is not None},
                 'cyclic Comment replies')
    check_cycles(groups, 'cyclic Identity membership')
    publications = sum(kind == 'Publication' for kind in kinds.values())
    nested = sum(to is not None for _, to in comments.values())
    counts = dict(entities=len(kinds), sources=source_count, publications=publications,
                  comments=len(comments), posts=publications + len(comments),
                  direct_replies=len(comments) - nested, nested_replies=nested)
    return kinds, groups, chats, counts


def check_old(row, kinds, groups, chats, comparing):
    """Check 0.5 references and collections. Normalize only for inverse comparison."""
    def target(value, expected):
        require(kinds.get(link(value)) in expected, 'missing or wrong link target')

    def unordered(values, expected=None):
        require(isinstance(values, list), 'invalid set')
        for value in values:
            if expected:
                target(value, expected)
            else:
                require(isinstance(value, str), 'invalid token set')
        require(len(values) == len(set(values)), 'duplicate set value')
        if comparing:
            values.sort()

    def ordered(key, expected):
        items = positions(data[key])
        for _, value in items:
            if key == 'entries':
                fields(value, 'title blob')
            else:
                target(value, expected)
        if comparing:
            data[key] = items
        return items

    kind, data = row['type'], row['data']
    if comparing:
        row['sources'].sort(key=encode)
    if kind == 'Identity':
        members = data['members']
        if members is not None:
            require(isinstance(members, list), 'invalid members')
            for member in members:
                fields(member, 'identity role')
                target(member['identity'], {'Identity'})
            require(len({encode(m) for m in members}) == len(members), 'duplicate member')
            if comparing:
                members.sort(key=encode)
        return
    if kind == 'Contact':
        unordered(data['aliases'])
        unordered(data['identities'], {'Identity'})
        return

    parent = data
    if kind in CONTENT:
        parent = data['content']
        fields(parent, 'record title')
        if kind == 'FileCollection':
            require(ordered('entries', None), 'empty FileCollection')
        elif kind == 'Writing':
            require(wire.nonblank(data['body']), 'invalid Writing body')
    record = parent['record']
    fields(record, 'creator created subjects tags')
    creator = record['creator']
    if creator is not None:
        target(creator, {'Identity'})
    unordered(record['subjects'], {'Contact'})
    unordered(record['tags'])

    if kind in ('Publication', 'Email') and data['body'] is not None:
        target(data['body'], {'Writing'})
    if kind == 'Publication':
        require(ordered('attachments', CONTENT) or data['body'], 'empty Publication')
        ordered('like_users', {'Identity'})
        for key in ('device', 'location'):
            require(data[key] is None or isinstance(data[key], str), 'invalid Publication token')
        for key in ('reads', 'likes'):
            require(data[key] is None or type(data[key]) is int, 'invalid Publication count')
    elif kind == 'Comment':
        items = ordered('contents', {'Writing'})
        require(len(items) == 1 and items[0][0] == 0,
                'Comment requires exactly one Writing at position zero')
    elif kind == 'Email':
        unordered(data['attachments'], CONTENT)
        for key in ('to', 'cc', 'bcc'):
            ordered(key, {'Identity'})
        if data['reply_to'] is not None:
            target(data['reply_to'], {'Email'})
    elif kind == 'ChatMessage':
        require(ordered('contents', CONTENT), 'empty ChatMessage')
        group = link(data['group'])
        require(group in groups and (creator is None or link(creator) in groups[group]),
                'invalid group or ChatMessage author')
        if data['reply_to'] is not None:
            require(chats.get(link(data['reply_to'])) == group, 'missing or cross-group reply')


def convert_row(row):
    data = row['data']
    if row['type'] == 'Publication':
        row['type'] = 'Post'
        data['reply_to'] = None
    elif row['type'] == 'Comment':
        row['type'] = 'Post'
        row['data'] = dict(record=data['record'], body=positions(data['contents'])[0][1],
                           reply_to=data['reply_to'] or data['publication'], attachments=[],
                           device=None, location=None, reads=None, likes=None, like_users=[])


def post_roots(stream, digest):
    """Resolve the re-export's forest without consulting the old IDs or edges."""
    parents, roots = {}, {}
    for row in rows(stream, NEW, digest):
        if row['type'] == 'Post':
            to = row['data']['reply_to']
            if to is None:
                roots[row['id']] = row['id']
            else:
                parents[row['id']] = link(to)
    # Move each edge out of parents exactly once. An unresolved node without
    # an edge either was never a Post or is already on the current path.
    for start in list(parents):
        path = []
        node = start
        while node not in roots:
            require(node in parents, 'missing Post or cyclic reply')
            path.append(node)
            node = parents.pop(node)
        for child in path:
            roots[child] = roots[node]
    return roots


def undo_row(row, roots):
    """Recover both 0.5 edges and reject every unaccounted-for new field."""
    if row['type'] != 'Post':
        return
    data = row['data']
    to = data.pop('reply_to')
    if to is None:
        row['type'] = 'Publication'
        return
    require(not positions(data['attachments']) and not positions(data['like_users'])
            and all(data[k] is None for k in ('device', 'location', 'reads', 'likes')),
            'unexpected metadata or attachments on former Comment')
    publication = str(roots[row['id']])
    row['type'] = 'Comment'
    row['data'] = dict(record=data['record'], contents=[data['body']],
                       publication=publication, reply_to=None if to == publication else to)


def process(stream, *, output=None, exported=None):
    before, after = hashlib.sha256(), hashlib.sha256()
    kinds, groups, chats, counts = index_old(stream, before)
    comparing = exported is not None
    if comparing:
        indexed, checked = hashlib.sha256(), hashlib.sha256()
        roots = post_roots(exported, indexed)
        exported.seek(0)
        new_rows = rows(exported, NEW, checked)
    stream.seek(0)
    for row in rows(stream, OLD, after):
        check_old(row, kinds, groups, chats, comparing)
        if comparing:
            other = next(new_rows, None)
            require(other and other['id'] == row['id'], 'missing or wrong re-export ID')
            undo_row(other, roots)
            check_old(other, kinds, groups, chats, True)
            require(encode(row) == encode(other), 'reconstructed export differs')
        else:
            convert_row(row)
            output.write(encode(row) + b'\n')
    require(before.digest() == after.digest(), 'old export changed during processing')
    if comparing:
        require(next(new_rows, None) is None, 'extra re-export row')
        require(indexed.digest() == checked.digest(), 're-export changed during comparison')
    return counts


def run(mode, old, target):
    require(mode in ('convert', 'compare'), 'invalid mode')
    try:
        with old.open('rb') as stream:
            if mode == 'compare':
                with target.open('rb') as exported:
                    return process(stream, exported=exported)
            if os.path.lexists(target):
                raise FileExistsError
            with tempfile.NamedTemporaryFile(dir=target.parent) as output:
                counts = process(stream, output=output)
                output.flush()
                os.fsync(output.fileno())
                os.link(output.name, target)  # atomic, no replacement even on a late collision
                return counts
    except (ValueError, TypeError, KeyError, AttributeError, RecursionError):
        raise Invalid('invalid JSON, field or structure') from None


def main():
    usage = 'usage: upgrade_post.py convert OLD NEW | compare OLD REEXPORTED'
    if sys.argv[1:] in (['-h'], ['--help']):
        print(usage)
        return
    if len(sys.argv) != 4 or sys.argv[1] not in ('convert', 'compare'):
        sys.exit(usage)
    try:
        print(json.dumps(run(sys.argv[1], Path(sys.argv[2]), Path(sys.argv[3]))))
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
