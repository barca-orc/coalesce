from shop.schema import build


def test_jobs_table_exists():
    assert build().execute("SELECT count(*) FROM sqlite_master WHERE name = 'jobs'").fetchone() == (1,)
