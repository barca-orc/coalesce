from shop import columns


def test_boot_reads_its_own_database():
    columns._known = None
    assert columns.known_columns({'columns': ['id']}) == {'id'}
