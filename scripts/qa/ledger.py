"""Independent SQLite integration cases with a deterministic starting database."""

import hashlib
import json
import os
import sqlite3
import sys
import tempfile
import time
from contextlib import closing
from pathlib import Path


def populate(path, rows):
    with closing(sqlite3.connect(path)) as db, db:
        db.execute(
            "CREATE TABLE accounts(id INTEGER PRIMARY KEY, balance INTEGER CHECK(balance>=0), region INTEGER)"
        )
        db.executemany(
            "INSERT INTO accounts VALUES (?,?,?)",
            ((i, 1_000 + i % 997, i % 37) for i in range(rows)),
        )
        db.execute("CREATE INDEX region_balance ON accounts(region,balance)")


def exercise(path, rows, group):
    start = time.perf_counter_ns()
    totals = (rows, sum(1_000 + i % 997 for i in range(rows)))
    query = "SELECT COUNT(*), SUM(balance) FROM accounts"
    with closing(sqlite3.connect(path)) as db:
        assert db.execute(query).fetchone() == totals
        assert db.execute("SELECT balance FROM accounts WHERE id=0").fetchone() == (
            1_000,
        )
        with db:
            db.execute("UPDATE accounts SET balance=balance-? WHERE id=0", (group,))
            db.execute(
                "UPDATE accounts SET balance=balance+? WHERE id=?", (group, group)
            )
        try:
            with db:
                db.execute("UPDATE accounts SET balance=0 WHERE region=3")
                db.execute("UPDATE accounts SET balance=-1 WHERE id=0")
        except sqlite3.IntegrityError:
            pass
        else:
            raise RuntimeError("negative balance was accepted")
    with closing(sqlite3.connect(path)) as db:
        assert db.execute("PRAGMA integrity_check").fetchall() == [("ok",)]
        assert db.execute(query).fetchone() == totals
        assert db.execute("SELECT balance FROM accounts WHERE id=0").fetchone() == (
            1_000 - group,
        )
        assert db.execute(
            "SELECT balance FROM accounts WHERE id=?", (group,)
        ).fetchone() == (1_000 + group % 997 + group,)
        report = db.execute(
            "SELECT region,SUM(balance) FROM accounts GROUP BY region ORDER BY region"
        ).fetchall()
        digest = hashlib.sha256(repr(report).encode()).hexdigest()
    print(
        json.dumps(
            {
                "group": group,
                "sha256": digest,
                "body_ns": time.perf_counter_ns() - start,
            }
        )
    )


def main():
    if not __debug__:
        raise RuntimeError("assertions must stay enabled")
    rows, group = map(int, sys.argv[1:])
    if group == 0:
        populate(os.environ["AOS_FIXTURE"], rows)
    elif "AOS_FIXTURE" in os.environ:
        exercise(os.environ["AOS_FIXTURE"], rows, group)
    else:
        with tempfile.TemporaryDirectory(dir=".") as scratch:
            path = Path(scratch) / "input"
            populate(path, rows)
            exercise(path, rows, group)


if __name__ == "__main__":
    main()
