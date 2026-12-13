from pathlib import Path

HERE = Path(__file__).parent.parent


def test_every_species_is_listed():
    listed = set((HERE / "tidepool/species/LIST.txt").read_text().split())
    found = {p.stem for p in (HERE / "tidepool/species").glob("*.py")} - {"__init__"}
    assert found == listed, f"species files not in LIST.txt: {sorted(found - listed)}"
