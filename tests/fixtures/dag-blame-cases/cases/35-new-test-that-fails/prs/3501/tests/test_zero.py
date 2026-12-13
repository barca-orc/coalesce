from billing.total import total


def test_zero():
    assert total(0) == 1
