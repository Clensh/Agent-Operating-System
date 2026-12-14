"""Build the file tests once with the Agent OS SDKs. No dependency downloads."""

import os
import subprocess
from pathlib import Path

from . import compiled, interpreted


def build(root: Path, count: int):
    commands = {}
    home = root / "home"
    home.mkdir()
    env = dict(
        os.environ,
        HOME=str(home),
        CARGO_HOME=str(home / ".cargo"),
        XDG_CACHE_HOME=str(home / "cache"),
        GOPROXY="off",
        GOWORK="off",
        GOTOOLCHAIN="local",
        GOENV="off",
        GOMAXPROCS="1",
        GOCACHE=str(home / "go-cache"),
        DOTNET_NOLOGO="1",
        DOTNET_CLI_HOME=str(home),
        DOTNET_CLI_TELEMETRY_OPTOUT="1",
        DOTNET_PROCESSOR_COUNT="1",
        ZIG_GLOBAL_CACHE_DIR=str(home / "zig"),
    )

    def write(name, body):
        path = root / name
        path.write_text(body.replace("__N__", str(count)).strip() + "\n")
        return str(path)

    def invoke(*args):
        subprocess.run(
            args, cwd=root, env=env, stdout=subprocess.DEVNULL, check=True, timeout=360
        )

    def native(name, src, code, compiler, *flags):
        output = str(root / name)
        invoke(compiler, *flags, write(src, code), "-o", output)
        commands[name] = [output]

    native("c", "case.c", compiled.C, "cc", "-std=c17", "-O2")
    native("cpp", "case.cc", compiled.CXX, "c++", "-std=c++17", "-O2")
    native("rust", "case.rs", compiled.RUST, "rustc", "--edition=2024", "-O")
    native("swift", "case.swift", compiled.SWIFT, "swiftc", "-O")
    go = write("case.go", compiled.GO)
    invoke("go", "build", "-o", str(root / "go"), go)
    commands["go"] = [str(root / "go")]
    invoke("javac", write("FilesTest.java", compiled.JAVA))
    commands["java"] = [
        "java",
        "-XX:ActiveProcessorCount=1",
        "-Xmx192m",
        "-cp",
        str(root),
        "FilesTest",
    ]

    (root / "cs").mkdir()
    write("cs/Program.cs", compiled.CS)
    write(
        "cs/Probe.csproj",
        """<Project Sdk="Microsoft.NET.Sdk">
  <PropertyGroup>
    <TargetFramework>net10.0</TargetFramework>
    <OutputType>Exe</OutputType>
  </PropertyGroup>
</Project>""",
    )
    write(
        "cs/NuGet.Config",
        "<configuration><packageSources><clear/></packageSources></configuration>",
    )
    invoke(
        "dotnet",
        "build",
        "cs/Probe.csproj",
        "--disable-build-servers",
        "-c",
        "Release",
        "-o",
        "cs/out",
    )
    commands["csharp"] = ["dotnet", str(root / "cs/out/Probe.dll")]

    for name, file, body, args in (
        ("python", "case.py", interpreted.PYTHON, ["python3", "-IB"]),
        ("javascript", "case.cjs", interpreted.JS, ["node"]),
        ("bash", "case.sh", interpreted.BASH, ["bash", "--noprofile", "--norc"]),
        ("elixir", "case.exs", interpreted.ELIXIR, ["elixir", "--erl", "+S 1:1"]),
        ("lua", "case.lua", interpreted.LUA, ["lua"]),
        ("php", "case.php", interpreted.PHP, ["php"]),
        ("perl", "case.pl", interpreted.PERL, ["perl"]),
        ("ruby", "case.rb", interpreted.RUBY, ["ruby"]),
    ):
        commands[name] = [*args, write(file, body)]
    types = """declare function require(id: "node:fs"): {
  writeSync(fd: number, text: string): number
  readSync(fd: number, buffer: Uint8Array): number
  readFileSync(id: number | string, encoding: "utf8"): string
  writeFileSync(name: string, text: string): void
}
"""
    ts = write("typed.ts", types + interpreted.JS)
    invoke("tsc", "--target", "es2022", "--strict", "--skipLibCheck", ts)
    commands["typescript"] = ["node", str(root / "typed.js")]

    zig = write("case.zig", compiled.ZIG)
    invoke(
        "zig",
        "build-exe",
        zig,
        "-O",
        "ReleaseSmall",
        "-lc",
        "-femit-bin=" + str(root / "zig"),
    )
    commands["zig"] = [str(root / "zig")]
    return commands
