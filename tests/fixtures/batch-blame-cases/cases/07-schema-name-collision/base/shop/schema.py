import sqlite3
from pathlib import Path


def build():
    db = sqlite3.connect(':memory:')
    for path in sorted((Path(__file__).parent / 'migrations').glob('*.sql')):
        db.executescript(path.read_text())
    return db
