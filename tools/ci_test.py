"""Run locked Rust tests without sharing writable state across CI users."""

import subprocess
import tempfile

with tempfile.TemporaryDirectory(prefix="lark-test-") as target:
    subprocess.run(["cargo", "test", "--locked", "--target-dir", target], check=True)
