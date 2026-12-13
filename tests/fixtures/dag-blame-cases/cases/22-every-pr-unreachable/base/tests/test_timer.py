from billing.timer import spin


def test_spin():
    assert spin() < 0.5
