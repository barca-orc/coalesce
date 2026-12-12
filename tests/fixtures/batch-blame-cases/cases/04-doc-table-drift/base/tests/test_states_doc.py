from pathlib import Path

from shop.states import STATES

DOC = Path(__file__).parent.parent / 'docs' / 'states.md'


def tables(text):
    out, current = [], []
    for line in text.splitlines():
        if line.startswith('|'):
            current.append([cell.strip() for cell in line.strip('|').split('|')])
        elif current:
            out.append(current)
            current = []
    if current:
        out.append(current)
    return out


def test_doc_matches_code():
    table = next(t for t in tables(DOC.read_text()) if t[0][0] == 'State')
    assert [row[0] for row in table[2:]] == STATES
