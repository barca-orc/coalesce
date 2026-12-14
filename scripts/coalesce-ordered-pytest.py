#!/usr/bin/env python3
"""Run serial pytest and report the actual file order at the checked-out revision."""

import json
import os
from pathlib import Path
import subprocess
import sys

import pytest


MARKER = "COALESCE_TEST_ORDER_V1 "


class TestOrder:
    def __init__(self, repo, revision, request):
        self.repo = repo
        self.revision = revision
        self.request = request
        self.files = []
        self.ran = set()
        self.node_ids = {}
        self.parallel = False

    @pytest.hookimpl(trylast=True)
    def pytest_collection_modifyitems(self, config, items):
        self.parallel = bool(config.getoption("numprocesses", default=0))
        for item in items:
            path = item.path.relative_to(self.repo).as_posix()
            suffix = item.nodeid.partition("::")[2]
            self.node_ids[item.nodeid] = (path, f"{path}::{suffix}" if suffix else path)
        if self.request is None:
            return
        if self.parallel:
            raise pytest.UsageError("Ordered validation requires a serial pytest run")
        files = self.request["files"]
        positions = {file: index for index, file in enumerate(files)}
        selected = [item for item in items if self.node_ids[item.nodeid][0] in positions]
        if set(files) != {self.node_ids[item.nodeid][0] for item in selected}:
            raise pytest.UsageError("An ordered test file did not collect on the target")
        removed = [item for item in items if self.node_ids[item.nodeid][0] not in positions]
        items[:] = sorted(selected, key=lambda item: positions[self.node_ids[item.nodeid][0]])
        if removed:
            config.hook.pytest_deselected(items=removed)

    def pytest_runtest_logstart(self, nodeid):
        if nodeid in self.node_ids:
            path, _ = self.node_ids[nodeid]
            if not self.files or self.files[-1] != path:
                self.files.append(path)

    def pytest_runtest_logreport(self, report):
        if report.nodeid in self.node_ids and (
            (report.when == "call" and not report.skipped) or report.failed
        ):
            self.ran.add(self.node_ids[report.nodeid][1])

    def receipt(self):
        if self.parallel or not self.files or len(set(self.files)) != len(self.files):
            return
        tests = []
        if self.request is not None:
            if self.files != self.request["files"]:
                return
            for wanted in self.request["tests"]:
                wanted_file, _, selector = wanted.partition("::")
                matches = [
                    actual
                    for actual in self.ran
                    if actual.partition("::")[2] == selector
                    and (
                        actual.partition("::")[0] == wanted_file
                        or actual.partition("::")[0].endswith("/" + wanted_file)
                    )
                ]
                if len(matches) == 1:
                    tests.append(matches[0])
        print(MARKER + json.dumps({"revision": self.revision, "files": self.files, "tests": tests}))


def git_value(option):
    return subprocess.check_output(["git", "rev-parse", option], text=True).strip()


if __name__ == "__main__":
    raw = os.environ.get("COALESCE_TEST_ORDER")
    request = json.loads(raw) if raw else None
    plugin = TestOrder(Path(git_value("--show-toplevel")), git_value("HEAD"), request)
    result = pytest.main(sys.argv[1:], plugins=[plugin])
    plugin.receipt()
    sys.exit(result)
