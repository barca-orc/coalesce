from tidepool import anemone, probe


def test_anemone_level():
    assert anemone.anemone_level(2) == 2


def test_anemone_reads_salt():
    assert probe.read("salt") > 0


def test_anemone_reads_light():
    assert probe.read("light") > 0


def test_anemone_reads_warmth():
    assert probe.read("warmth") > 0
