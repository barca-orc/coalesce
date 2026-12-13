from pathlib import Path

ROOT = Path(__file__).parent.parent


def write():
    fields = (ROOT / 'schema' / 'fields.txt').read_text().split()
    (ROOT / 'gen').mkdir(exist_ok=True)
    (ROOT / 'gen' / 'fields.py').write_text(f'FIELDS = {fields}\n')
