from tidepool import probe


def test_probe_salt():
    assert probe.read("salt") > 0


def test_probe_light():
    assert probe.read("light") > 0
