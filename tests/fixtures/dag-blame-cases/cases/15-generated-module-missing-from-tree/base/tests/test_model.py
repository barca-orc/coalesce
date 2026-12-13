from billing.model import header


def test_header():
    assert header() == 'id,total'
