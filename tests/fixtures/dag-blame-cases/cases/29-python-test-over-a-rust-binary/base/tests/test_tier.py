from billing.native import tier


def test_tier():
    assert tier(100) == 'gold'
