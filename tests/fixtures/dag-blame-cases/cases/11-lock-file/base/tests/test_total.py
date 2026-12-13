from billing.total import total


def test_total():
    assert total(0.128) == 13
