"""One record layout with independent queries, updates and full-file hashes."""
import hashlib
import re
import struct
from functools import lru_cache

GROUPS = range(1, 9)


@lru_cache(maxsize=1)
def dense_digest():
    # Build the expected stream independently of the C file generator.
    expected = hashlib.sha256()
    stride = (64 << 20) // 128
    pad = b"\xa5" * stride
    for i in range(128):
        expected.update(pad[:1328])
        expected.update(struct.pack("=QQ", i + 1, 10000 + 5 * i))
        expected.update(pad[1344:])
    return expected.hexdigest()


def step(root, layout, workspace, readers, shared):
    digest = layout == "digest"
    base = [str(root / "records")]

    def command(group):
        if digest and group:
            verify = r'''hash=$(openssl dgst -sha256 -r < "$AOS_FIXTURE")
test "${hash%% *}" = "$2"
printf 'group=%s ok digest=%s\n' "$1" "$2"'''
            return ["sh", "-ec", verify, "check", str(group), dense_digest()]
        args = [*base, str(group), "2" if digest else str(layout)]
        return [*args, "read"] if readers and group else args

    fixture = {"argv": command(0), "max_mib": 64, "scratch": not workspace}
    if shared:
        fixture["read_only"] = True
    return {
        "id": "records",
        "memory_mib": 192,
        **({} if workspace else {"scratch_mib": 136}),
        "suite": {
            "fixture": fixture,
            "cases": [{"id": f"case{i}", "argv": command(i)} for i in GROUPS],
            "case_memory_mib": 32,
        },
    }


def storage(job, workspace, shared, digest):
    pattern = r"^group=(\d+) ok " + (
        r"digest=([a-f0-9]{64})$" if digest else r"blocks=(\d+)$"
    )
    pairs = re.findall(pattern, job["stdout"], re.MULTILINE)
    seed = job["suite"]["fixture"]
    if (
        [int(i) for i, _ in pairs] != list(GROUPS)
        or (digest and any(value != dense_digest() for _, value in pairs))
        or (not workspace and job.get("scratch") != "tmpfs")
        or seed["scratch"] == workspace
        or seed.get("shared", False) != shared
        or seed["copies"] != (1 if shared else len(GROUPS))
        or seed["bytes"] != 64 << 20
    ):
        raise RuntimeError("unverified reader, copy count or fixture storage")
    return {
        "copy_us": seed["sum_copy_us"],
        "setup_ms": seed["setup_ms"],
        "copies": seed["copies"],
        "reflinks": seed["reflinks"],
        "hole_bytes": seed.get("hole_bytes", 0),
        "allocated_per_copy": [] if digest else [int(n) * 512 for _, n in pairs][:seed["copies"]],
    }
