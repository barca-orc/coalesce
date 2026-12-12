from shop.columns import known_columns
from shop.db import SHARED


def test_store_columns():
    assert known_columns(SHARED) == {'id', 'name'}
