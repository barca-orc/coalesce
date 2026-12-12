from shop.report import header


def test_header():
    assert header() == ['id', 'name']
