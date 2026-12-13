"""Merges the managed block of a GitHub issue body without touching anything outside it.

Usage: py -I .claude/skills/issues/block.py CURRENT BLOCK OUT [--replace-edited]
       py -I .claude/skills/issues/block.py --test

CURRENT holds the issue's present body (an empty file for a new issue), BLOCK the new managed text
without markers, and OUT receives the body to publish. Everything outside the markers is kept byte
for byte. A body without a block gets the block appended after the existing text.

Exit 0: OUT is written and the difference is printed. Exit 3: the body already holds this block, OUT
is not written and nothing needs publishing. Exit 2: nothing is written, because the markers are
damaged or repeated, BLOCK itself holds a marker, or the present block was changed by hand since it
was written. Read that change first; --replace-edited then discards it.
"""
import difflib
import hashlib
import re
import sys

BEGIN = re.compile(r'<!-- templeos-issues:begin sha256=([0-9a-f]{64}) -->')
END = '<!-- templeos-issues:end -->'
MARK = 'templeos-issues:'


def clean(text):
    return text.replace('\r\n', '\n').strip('\n')


def wrap(block):
    block = clean(block)
    digest = hashlib.sha256(block.encode('utf-8')).hexdigest()
    return f'<!-- templeos-issues:begin sha256={digest} -->\n{block}\n{END}'


def merge(current, block, replace_edited=False):
    """(new body, None), or (None, reason) when nothing may be written."""
    if MARK in block:
        return None, 'BLOCK holds a marker: pass the managed text alone'
    new = wrap(block)
    begins = list(BEGIN.finditer(current))
    if current.count(MARK) != 2 * len(begins) or current.count(END) != len(begins) or len(begins) > 1:
        return None, 'the body has damaged or repeated markers: repair it by hand'
    if not begins:
        tail = current.replace('\r\n', '\n')
        gap = '' if not tail or tail.endswith('\n\n') else '\n' if tail.endswith('\n') else '\n\n'
        return current + gap + new + '\n', None
    start, end = begins[0].start(), current.find(END)
    if end < begins[0].end():
        return None, 'the end marker comes before the begin marker: repair it by hand'
    old = clean(current[begins[0].end():end])
    if hashlib.sha256(old.encode('utf-8')).hexdigest() != begins[0][1] and not replace_edited:
        return None, 'the block was edited by hand: read that edit, then pass --replace-edited'
    if old == clean(block) and begins[0][1] == hashlib.sha256(old.encode('utf-8')).hexdigest():
        return current, None
    return current[:start] + new + current[end + len(END):], None


def test():
    block = 'Outcome\n\n1. One'
    body, why = merge('', block)
    assert why is None and body == wrap(block) + '\n'
    assert merge(body, block) == (body, None)                       # idempotent
    user = 'User text\r\n\r\n- [x] theirs\r\n'
    first, _ = merge(user, block)
    assert first.startswith(user + '\n<!-- templeos-issues:begin')
    assert merge(user + '\r\n\r\n', block)[0].startswith(user + '\r\n\r\n')
    after = first + '\r\nA later note by the user\r\n'
    second, why = merge(after, 'Outcome\n\n1. Two')
    assert why is None and second.startswith(user + '\n')
    assert second.endswith('\r\nA later note by the user\r\n') and '1. Two' in second and '1. One' not in second
    crlf = body.replace('\n', '\r\n')
    assert merge(crlf, block) == (crlf, None)
    edited = second.replace('1. Two', '1. Two, and a hand edit')
    assert merge(edited, block)[0] is None and 'by hand' in merge(edited, block)[1]
    assert '1. One' in merge(edited, block, True)[0]
    for broken in (second.replace(END, ''), second + wrap(block), second.replace('sha256=', 'sha256=z'),
                   END + second, second.replace(END, '', 1) + END + END):
        assert merge(broken, block)[0] is None, broken
    swapped = END + '\n' + wrap(block).replace('\n' + END, '')
    assert 'before' in merge(swapped, block)[1]
    assert merge('', 'x ' + END)[0] is None
    print('ok')
    return 0


def main(args):
    if args == ['--test']:
        return test()
    replace_edited = '--replace-edited' in args
    args = [a for a in args if a != '--replace-edited']
    if len(args) != 3:
        sys.exit(__doc__)
    # newline='' keeps the body's own line endings outside the block.
    with open(args[0], encoding='utf-8', newline='') as f:
        current = f.read()
    with open(args[1], encoding='utf-8', newline='') as f:
        block = f.read()
    body, why = merge(current, block, replace_edited)
    if body is None:
        print(f'refused: {why}')
        return 2
    if body == current:
        print('unchanged: nothing to publish')
        return 3
    sys.stdout.writelines(difflib.unified_diff(current.splitlines(True), body.splitlines(True), 'current', 'proposed'))
    with open(args[2], 'w', encoding='utf-8', newline='') as f:
        f.write(body)
    return 0


if __name__ == '__main__':
    sys.exit(main(sys.argv[1:]))
