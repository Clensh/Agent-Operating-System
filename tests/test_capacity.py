"""Exercise the installer's capacity calculation without changing the host."""

import json
import subprocess
import unittest
from pathlib import Path

SCRIPT = Path(__file__).resolve().parents[1] / "os/native/resources"


def plan(cores, mib, valid=True):
    run = subprocess.run(
        ["bash", str(SCRIPT), "--plan", str(cores), str(mib)],
        check=False,
        capture_output=True,
        text=True,
        timeout=4,
    )
    if valid:
        if run.returncode:
            raise AssertionError(run.stderr)
        return json.loads(run.stdout)
    if run.returncode == 0 or run.stdout:
        raise AssertionError(run)
    return None


class Capacity(unittest.TestCase):
    def test_limit_is_independent_of_build_slots_and_keeps_interactive_headroom(self):
        for cores, mib, tasks, jobs in [
            (1, 3072, 384, 1),
            (2, 3819, 512, 2),
            (1, 3819, 512, 1),
            (16, 8192, 1344, 7),
            (256, 131072, 2048, 64),
        ]:
            with self.subTest(cores=cores, mib=mib):
                limits = plan(cores, mib)
                self.assertEqual(limits["worker_tasks"], tasks)
                self.assertEqual(limits["workspace_tasks"] - tasks, 1152)
                self.assertEqual(limits["build_jobs"], jobs)
        sample = plan(2, 3819)
        self.assertEqual(sample["worker_high_mib"], 1658)
        self.assertEqual(sample["worker_max_mib"], 1895)

    def test_invalid_capacity_never_becomes_an_install_request(self):
        for cores, mib in [(2, 2999), (0, 3819), ("-1", 4096), ("1+1", 4096), (4, "08")]:
            with self.subTest(cores=cores, mib=mib):
                plan(cores, mib, valid=False)
