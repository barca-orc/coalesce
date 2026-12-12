from shop.schema import build


def test_only_the_index_matches():
    rows = build().execute("SELECT name FROM sqlite_master WHERE name LIKE 'jobs_op%' ORDER BY name").fetchall()
    assert rows == [('jobs_op_idx',)]
