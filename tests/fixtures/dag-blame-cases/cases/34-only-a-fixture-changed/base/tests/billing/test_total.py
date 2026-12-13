from billing.total import total


def test_total(net):
    assert total(net) == 125
