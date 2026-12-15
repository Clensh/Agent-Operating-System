# Avoid a full input copy for each test

A test that changes one byte of a 24 MiB ZIP can spend most of its time making a writable copy. The suite can build **one read-only input** and each test can choose how to make isolated changes in memory. This works even on one CPU. It requires a test that can accept a buffer or a file-like object.

[Declare the input as read-only](test-execution.md#let-readers-share-one-file) only when no command changes the underlying file or its directory. Agent OS sets `AOS_FIXTURE` to the input path. With multiple readers the Linux worker tries to share one monitored file. Check `suite.fixture.shared` in the result. A private read-only file is also suitable.

| What the test does | Starting point |
| --- | --- |
| Reads only metadata | Open the file normally or use immutable bytes. |
| Applies a few known, fixed-size edits and has exclusive access to a buffer | Save the old bytes before each edit. Restore them in reverse order during cleanup. |
| Calls a library that can make arbitrary changes inside the buffer | Give each test a new private memory mapping or copy. |
| Rewrites or scans most pages | Benchmark a plain copy first. |
| Tests file locking, synchronization, growth, journals or persistence | Give it a [private writable file](test-execution.md#share-an-input-without-sharing-writes) on appropriate storage. |

## A fresh private view per test

Python’s [copy-on-write access mode](https://docs.python.org/3/library/mmap.html) lets a test change its view without changing the reference. This example expects a known-good ZIP containing `metadata.json`.

```python
import mmap
import os
import unittest
import zipfile


class Image(mmap.mmap):
    def seekable(self):  # Required for ZipFile.open on Python 3.12
        return True


class DamagedZip(unittest.TestCase):
    def test_missing_end_record(self):
        with open(os.environ["AOS_FIXTURE"], "rb") as source:
            with Image(source.fileno(), 0, access=mmap.ACCESS_COPY) as data:
                with zipfile.ZipFile(data) as original:
                    self.assertTrue(original.read("metadata.json"))
                # The test fixture has an ordinary end record and no ZIP comment.
                self.assertEqual(data[-22:-18], b"PK\x05\x06")
                data[-22] = ord("?")
                self.assertRaises(zipfile.BadZipFile, zipfile.ZipFile, data)
            with zipfile.ZipFile(source) as clean:
                self.assertIn("metadata.json", clean.namelist())
```

On Linux the corresponding [`mmap` operation](https://man7.org/linux/man-pages/man2/mmap.2.html) uses a read-only descriptor, `PROT_READ | PROT_WRITE` and `MAP_PRIVATE`. Use the real file length, handle failures, and unmap only after the last user has closed the image. Never truncate or replace the backing object while a mapping is active. Avoid shared writable mappings. The worker’s filesystem watches cannot validate every memory-mapped change.

For a fixed-size SQLite test database, [`sqlite3_deserialize`](https://www.sqlite.org/c3ref/deserialize.html) can use a caller-owned view. Use only a trusted, valid, complete non-WAL image with flags zero and equal image and buffer sizes. Keep malformed database tests out of this example. SQLite may read beyond the end of a corrupt image and requires extra readable space for that case. Check return values and close the database before releasing the view. Leave growth and persistence tests on ordinary databases.

## Restore a small set of changes

For a serial test class, a single buffer can serve many cases if **all changes** go through one helper. Python [runs registered cleanups in reverse order](https://docs.python.org/3/library/unittest.html#unittest.TestCase.addCleanup), even if a test fails. This makes overlapping edits safe to undo. Register cleanup before the first write.

```python
import io
import os
import unittest
import zipfile
from pathlib import Path


class ZipHeaders(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.data = io.BytesIO(Path(os.environ["AOS_FIXTURE"]).read_bytes())
        cls.addClassCleanup(cls.data.close)

    def setUp(self):
        self.data.seek(0)

    def _write(self, offset, raw):
        self.data.seek(offset)
        self.assertEqual(self.data.write(raw), len(raw))

    def patch(self, offset, raw):
        self.assertGreaterEqual(offset, 0)
        self.data.seek(offset)
        original = self.data.read(len(raw))
        self.assertEqual(len(original), len(raw))
        self.addCleanup(self._write, offset, original)
        self._write(offset, raw)

    def test_invalid_signature(self):
        with zipfile.ZipFile(self.data) as original:
            offset = original.getinfo("metadata.json").header_offset
        self.data.seek(offset)
        self.assertEqual(self.data.read(4), b"PK\x03\x04")
        self.patch(offset, b"?")
        with zipfile.ZipFile(self.data) as damaged:
            self.assertRaises(zipfile.BadZipFile, damaged.read, "metadata.json")
```

Use a new buffer per test if the program can close, resize, retain or modify it directly. Never give parallel tests a shared mutable cursor. For expensive inputs, also check a digest before and after the group. Budget for private dirty pages, decoded output and temporary data. A file-backed mapping can still consume memory proportional to the whole file.

## Results on real parsers and transactions

The [measurements](benchmarks/0.9.1-inputs.csv) contain 24 pairs per comparison after a warmup. The Linux groups ran serially on one vCPU with a 580 MiB limit. They shared one monitored file. RAM and Btrfs refer to its location. On the Mac the groups received individual read-only files. These are additional workloads, separate from the [210 checks in this repository](benchmarks/0.9.1.md).

All times below are medians in milliseconds. Each test column sums the indicated body times within each run before taking a median. A win is a lower sum for all tests in that pair. The group time includes the process, any per-group file preparation and final checks. Generating the common input is outside the comparison. The table shows both time inside the tests and the time a user waits for the group.

### ZIP files

In each run Python’s standard ZIP reader got the same 24 MiB payload and small metadata entry. Six tests changed headers or contents. They checked errors and a valid rewrite. A seventh only read metadata. An eighth damaged the last part of the payload and read through it with a CRC check. The baseline created an `io.BytesIO` for each case from one immutable byte string already in memory. All strategies checked the reference digest before and after the group.

| Storage · vCPU | Candidate | Six small edits | All eight | CPU for eight | Group | Wins |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| RAM · 0 | Private map | 34.51 → 0.98 | 46.81 → 13.16 | 46.84 → 13.18 | 162.46 → 119.99 | 24 |
| RAM · 0 | Restore edits | 34.51 → 0.76 | 46.81 → 10.63 | 46.84 → 10.65 | 162.46 → 125.41 | 24 |
| RAM · 1 | Private map | 39.88 → 1.12 | 53.28 → 14.20 | 53.34 → 14.22 | 190.87 → 138.36 | 24 |
| RAM · 1 | Restore edits | 39.88 → 0.85 | 53.28 → 11.83 | 53.34 → 11.85 | 190.87 → 131.88 | 24 |
| Btrfs · 0 | Private map | 40.71 → 1.23 | 56.08 → 17.96 | 56.11 → 17.98 | 206.12 → 162.89 | 24 |
| Btrfs · 0 | Restore edits | 40.71 → 0.92 | 56.08 → 13.63 | 56.11 → 13.65 | 206.12 → 160.23 | 24 |
| Btrfs · 1 | Private map | 33.50 → 1.03 | 45.63 → 13.93 | 45.44 → 13.01 | 164.41 → 123.50 | 24 |
| Btrfs · 1 | Restore edits | 33.50 → 0.82 | 45.63 → 11.16 | 45.44 → 11.18 | 164.41 → 136.45 | 24 |
| Mac | Private map | 6.19 → 11.23 | 8.97 → 13.89 | 8.60 → 3.91 | 100.50 → 117.35 | 2 |
| Mac | Restore edits | 6.19 → 0.46 | 8.97 → 2.04 | 8.60 → 1.92 | 100.50 → 91.26 | 24 |

On the Mac, recreating the mapping took longer than copying in this workload. Restoring edits lowered the eight-test median from 8.97 to 2.04 ms. Group latency moved much less, from 100.50 to 91.26 ms. The median process peak went from 76 to 52 MiB. Maximum resident set size can count aliases to the same physical pages. Read-only and full-scan results are separate in the table download.

### SQLite images

Each group ran sixteen independent transfers in a 48,000-account database. Both strategies used the same SQLite API, a fresh in-memory connection and the same SQL. The control allocated a buffer once and copied the complete image into it for every test. The candidate mapped the same fixed-size image privately for each test. Fourteen tests used indexed queries. Two also ran `PRAGMA quick_check`. Each verified rollback after a rejected balance, a successful transfer, a reopen, the affected balances and regional totals. Both strategies had to reject a separate damaged input before timing.

| Storage · vCPU | 14 indexed | Two with scans | All sixteen | CPU for sixteen | Group | Wins |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| RAM · 0 | 98.55 → 40.65 | 49.99 → 46.15 | 149.12 → 86.55 | 148.01 → 86.46 | 179.59 → 114.35 | 24 |
| RAM · 1 | 101.98 → 43.05 | 48.92 → 49.45 | 150.68 → 92.59 | 150.53 → 90.10 | 181.73 → 119.43 | 24 |
| Btrfs · 0 | 129.83 → 73.03 | 73.40 → 72.03 | 203.27 → 145.72 | 202.98 → 145.61 | 260.40 → 198.47 | 24 |
| Btrfs · 1 | 150.70 → 67.59 | 76.74 → 71.92 | 225.95 → 140.74 | 225.80 → 140.63 | 286.21 → 199.41 | 24 |
| Mac | 47.49 → 30.59 | 32.72 → 35.50 | 80.34 → 67.25 | 77.94 → 66.01 | 106.74 → 93.66 | 22 |

Private mapping avoids the initial whole-image copy. Some page faults then occur during the SQL calls. The download reports the input and SQL intervals separately, plus a control that omits the first indexed transaction. A fast input operation is useful only when the complete check benefits. A full scan can erase that advantage.
