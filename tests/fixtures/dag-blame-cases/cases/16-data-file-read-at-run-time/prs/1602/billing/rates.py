import csv
from pathlib import Path

TABLE = Path(__file__).parent.parent / 'data' / 'rates.csv'


def rate(code):
    with TABLE.open() as rows:
        return int(dict(csv.reader(rows))[code])


UNIT = 'cent'
