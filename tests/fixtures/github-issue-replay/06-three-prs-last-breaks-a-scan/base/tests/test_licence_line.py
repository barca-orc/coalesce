from pathlib import Path

HERE = Path(__file__).parent.parent


def test_every_file_has_the_licence_line():
    bare = [
        p.relative_to(HERE).as_posix()
        for p in sorted((HERE / "tidepool").glob("*.py"))
        if not p.read_text().startswith("# Licence:")
    ]
    assert not bare, f"no licence line: {bare}"
