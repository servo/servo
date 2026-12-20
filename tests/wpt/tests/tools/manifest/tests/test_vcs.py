# mypy: allow-untyped-defs

from unittest import mock

from .. import vcs


def make_file_system(tmp_path):
    (tmp_path / "tests").mkdir()
    return vcs.FileSystem(str(tmp_path / "tests"),
                          "/",
                          cache_path=str(tmp_path / "cache"),
                          manifest_path=str(tmp_path / "MANIFEST.json"))


def test_known_hash_drops_mtime(tmp_path):
    fs = make_file_system(tmp_path)
    fs.hash_cache = {"a.html": "abc"}
    fs.mtime_cache.data["a.html"] = 1.0

    def get_stat():
        raise AssertionError("a file with a known hash must not be stat'd")

    assert fs._make_file_info("a.html", get_stat) == ("a.html", "abc", True)
    assert "a.html" not in fs.mtime_cache.data
    assert fs.mtime_cache.modified


def test_vanished_file_is_skipped(tmp_path):
    fs = make_file_system(tmp_path)
    entry = mock.Mock()
    entry.stat.side_effect = FileNotFoundError
    with mock.patch.object(vcs, "walk", return_value=[(b"", [], [(b"gone.html", entry)])]):
        assert list(fs) == []
