import sqlite3
from pathlib import Path

MIGRATIONS = Path(__file__).parent.parent / 'migrations'


def connect():
    db = sqlite3.connect(':memory:')
    for path in sorted(MIGRATIONS.glob('*.sql')):
        db.executescript(path.read_text())
    return db
