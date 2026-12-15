"""One record layout with independent queries, updates and full-file hashes."""
import hashlib
import re
import struct
from functools import lru_cache

GROUPS = range(1, 9)


def readers_for(workload):
    if workload == "readers":
        return GROUPS
    if workload == "mixed":
        return [i for i in GROUPS if i not in (2, 7)]
    return []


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
        return [*args, "read"] if group in readers else args

    fixture = {"argv": command(0), "max_mib": 64, "scratch": not workspace}
    cases = [{"id": f"case{i}", "argv": command(i)} for i in GROUPS]
    if shared and len(readers) == len(GROUPS):
        fixture["read_only"] = True
    elif shared:
        for i, case in zip(GROUPS, cases):
            if i in readers:
                case["fixture_access"] = "read_only"
    return {
        "id": "records",
        "memory_mib": 192,
        **({} if workspace else {"scratch_mib": 136}),
        "suite": {
            "fixture": fixture,
            "cases": cases,
            "case_memory_mib": 32,
        },
    }


def storage(job, workspace, shared, digest, readers):
    pattern = r"^group=(\d+) ok " + (
        r"digest=([a-f0-9]{64})$" if digest else r"blocks=(\d+)$"
    )
    pairs = re.findall(pattern, job["stdout"], re.MULTILINE)
    seed = job["suite"]["fixture"]
    consumers = len(GROUPS)
    writers = consumers - len(readers)
    if (
        [int(i) for i, _ in pairs] != list(GROUPS)
        or (digest and any(value != dense_digest() for _, value in pairs))
        or (not workspace and job.get("scratch") != "tmpfs")
        or seed["scratch"] == workspace
        or seed.get("shared", False) != shared
        or seed["copies"] != (1 + writers if shared else consumers)
        or (shared and writers and (seed["readers"], seed["writers"]) != (len(readers), writers))
        or seed["bytes"] != 64 << 20
    ):
        raise RuntimeError("unverified reader, copy count or fixture storage")
    # Include the single shared file once, alongside each private writer.
    sizes = [] if digest else [
        int(n) * 512 for i, n in pairs
        if not shared or int(i) not in readers or int(i) == readers[0]
    ]
    return {
        "copy_us": seed["sum_copy_us"],
        "setup_ms": seed["setup_ms"],
        "copies": seed["copies"],
        "reflinks": seed["reflinks"],
        "hole_bytes": seed.get("hole_bytes", 0),
        "allocated_per_copy": sizes,
    }
