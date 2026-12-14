"""Exercise SQLite transactions in disposable test storage with full sync on."""

import hashlib
import json
import sqlite3
import sys
import tempfile
import time
from pathlib import Path


def run(database, count):
    with sqlite3.connect(database) as db:
        db.execute("PRAGMA journal_mode=DELETE")
        db.execute("PRAGMA synchronous=FULL")
        assert db.execute("PRAGMA synchronous").fetchone() == (2,)
        db.executescript(
            "CREATE TABLE accounts(id INTEGER PRIMARY KEY, balance INTEGER CHECK(balance>=0));"
            "CREATE TABLE transfers(id INTEGER PRIMARY KEY, amount INTEGER NOT NULL);"
            "INSERT INTO accounts VALUES (1,10000000), (2,10000000);"
        )
        expected = 0
        start = time.perf_counter_ns()
        for i in range(count):
            transfer = 1 + (i * 13) % 97
            with db:
                db.execute(
                    "UPDATE accounts SET balance=balance-? WHERE id=1", (transfer,)
                )
                db.execute(
                    "UPDATE accounts SET balance=balance+? WHERE id=2", (transfer,)
                )
                db.execute("INSERT INTO transfers VALUES (?,?)", (i, transfer))
            expected += transfer
            if i % 11 == 0:
                try:
                    with db:
                        db.execute("UPDATE accounts SET balance=0")
                        db.execute("INSERT INTO transfers VALUES (?,?)", (i, transfer))
                except sqlite3.IntegrityError:
                    pass
                else:
                    raise RuntimeError("duplicate transaction committed")
                assert db.execute("SELECT SUM(balance) FROM accounts").fetchone() == (
                    20000000,
                )
        elapsed = time.perf_counter_ns() - start
    db.close()
    with sqlite3.connect(database) as db:
        assert db.execute("PRAGMA integrity_check").fetchall() == [("ok",)]
        assert db.execute("SELECT balance FROM accounts ORDER BY id").fetchall() == [
            (10000000 - expected,),
            (10000000 + expected,),
        ]
        rows = db.execute("SELECT id, amount FROM transfers ORDER BY id").fetchall()
        assert rows == [(i, 1 + (i * 13) % 97) for i in range(count)]
    db.close()
    return {
        "body_ns": elapsed,
        "commits": count,
        "sha256": hashlib.sha256(str(rows).encode()).hexdigest(),
    }


if __name__ == "__main__":
    if not __debug__:
        raise RuntimeError("assertions must stay enabled")
    with tempfile.TemporaryDirectory() as work:
        print(json.dumps(run(Path(work) / "payments.db", int(sys.argv[1]))))
