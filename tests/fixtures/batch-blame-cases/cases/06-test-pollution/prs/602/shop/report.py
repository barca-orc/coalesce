from shop.columns import known_columns
from shop.db import SHARED


def header():
    return sorted(known_columns(SHARED))
