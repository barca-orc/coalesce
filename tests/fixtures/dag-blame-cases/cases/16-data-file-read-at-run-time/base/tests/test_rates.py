from billing.rates import rate


def test_rate():
    assert rate('north') == 5
