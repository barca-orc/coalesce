import os
from pathlib import Path

DEFAULTS = Path(__file__).parent.parent / 'deploy' / 'defaults.env'


def flag(name):
    pairs = dict(line.split('=') for line in DEFAULTS.read_text().split())
    return os.environ.get(name, pairs[name]) == 'on'
