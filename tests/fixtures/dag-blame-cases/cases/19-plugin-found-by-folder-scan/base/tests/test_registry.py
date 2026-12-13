from billing.registry import load


def test_rounding():
    assert load()['round'](1.7) == 2
