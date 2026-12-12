import sqlite3

import pytest

from shop.schema import build


def test_a_job_needs_an_operation():
    with pytest.raises(sqlite3.DatabaseError):
        build().execute('INSERT INTO jobs (op) VALUES (NULL)')
