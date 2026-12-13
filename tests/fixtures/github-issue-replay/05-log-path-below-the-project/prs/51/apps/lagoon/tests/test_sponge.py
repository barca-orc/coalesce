from lagoon import sponge


def test_sponge_level():
    assert sponge.sponge_level(2) == 2


def test_sponge_pores():
    assert sponge.pores(3) == 9
