from billing.fees import fees


def test_fees():
    assert fees(5) == 6
