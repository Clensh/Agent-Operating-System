"""Offline language projects for the slower on-host release check."""

FIXTURES = {
    "make": {
        "Makefile": ".PHONY: test\ntest:\n\t@mkdir -p build && $(CC) -O2 test.c -o build/probe && ./build/probe\n",
        "test.c": "#include <string.h>\nint main(void){return strspn(\"27x\", \"0123456789\")!=2;}\n",
    },
    "perl": {
        "t/path.t": "use Test::More tests => 2;\nuse File::Basename;\nis basename('src/a.pm'), 'a.pm';\nis dirname('src/a.pm'), 'src';\n",
    },
    "lua": {
        "tests/run.lua": "local text = 'naïve'\nassert(utf8.len(text) == 5)\nassert(#text == 6)\n",
    },
    "bash": {
        "tests/run.sh": "set -eu\nargs=('one entry' two)\n[[ $CI == true && ${#args[@]} == 2 && ${args[0]} == 'one entry' ]]\n",
    },
    "swift": {
        "Package.swift": """// swift-tools-version: 6.0
import PackageDescription
let package = Package(name: "Probe", targets: [
    .target(name: "Probe"),
    .testTarget(name: "ProbeTests", dependencies: ["Probe"])
])
""",
        "Sources/Probe/Text.swift": "public func letters(_ text: String) -> Int { text.count }\n",
        "Tests/ProbeTests/TextTests.swift": """import Probe
import XCTest
final class TextTests: XCTestCase {
    func testComposed() { XCTAssertEqual(letters("cafe\\u{301}"), 4) }
}
""",
    },
    "zig": {
        "build.zig": """const std = @import("std");
pub fn build(b: *std.Build) void {
    const tests = b.addTest(.{ .root_module = b.createModule(.{
        .root_source_file = b.path("probe.zig"),
        .target = b.standardTargetOptions(.{}),
    }) });
    const run = b.addRunArtifact(tests);
    run.has_side_effects = true;
    b.step("test", "Run tests").dependOn(&run.step);
}
""",
        "probe.zig": """const std = @import("std");
test "UTF-8 length" {
    try std.testing.expectEqual(@as(usize, 4), try std.unicode.utf8CountCodepoints("café"));
}
""",
    },
    "python": {
        "tests/test_paths.py": """import unittest
from pathlib import PurePosixPath
class Paths(unittest.TestCase):
    def test_components(self):
        self.assertEqual(PurePosixPath('a//b').parts, ('a','b'))
"""
    },
    "rust": {
        "Cargo.toml": '[package]\nname="probe"\nversion="0.1.0"\nedition="2024"\n',
        "src/lib.rs": '#[test] fn unicode() { assert_eq!("café".chars().count(), 4); }',
    },
    "npm": {
        "package.json": '{"scripts":{"test":"node --test"}}',
        "probe.test.js": """const test = require('node:test');
test('url encoding',()=>require('node:assert').equal(new URL('https://example.test/a b').pathname, '/a%20b'));
""",
    },
    "typescript": {
        "tsconfig.json": '{"compilerOptions":{"strict":true,"target":"ES2022"},"include":["*.ts"]}',
        "probe.ts": """type Key<T> = T extends { key: infer K } ? K : never
const id: Key<{ key: number }> = 4
// @ts-expect-error a string must be rejected here
const invalid: typeof id = 'no'
""",
    },
    "elixir": {
        "mix.exs": """defmodule AgentProbe.MixProject do
  use Mix.Project
  def project, do: [app: :agent_probe, version: "0.1.0", deps: []]
end
""",
        "test/test_helper.exs": "ExUnit.start()\n",
        "test/paths_test.exs": """defmodule PathsTest do
  use ExUnit.Case
  test "escape a query component" do
    assert URI.encode_www_form("a/b") == "a%2Fb"
  end
end
""",
    },
    "go": {
        "go.mod": "module example.test/probe\ngo 1.22\n",
        "url_test.go": """package probe
import ("testing"; "net/url"; "os"; "path/filepath")
func TestEscape(t *testing.T) {
    if url.PathEscape("a/b") != "a%2Fb" { t.Fatal("unescaped path") }
    marker := filepath.Join(os.Getenv("AOS_DATA"), "go-runs")
    f, err := os.OpenFile(marker, os.O_APPEND|os.O_CREATE|os.O_WRONLY, 0600)
    if err != nil { t.Fatal(err) }
    if _, err = f.WriteString("x"); err != nil { t.Fatal(err) }
    if err = f.Close(); err != nil { t.Fatal(err) }
}
""",
    },
    "cmake": {
        "CMakeLists.txt": """cmake_minimum_required(VERSION 3.16)
project(Probe CXX)
enable_testing()
add_executable(probe probe.cpp)
add_test(NAME string_probe COMMAND probe)
""",
        "probe.cpp": '#include <string>\nint main(){return std::string("abc").find("b")!=1;}',
    },
    "ruby": {"Rakefile": 'task :test do\n  abort "encoding" unless "café".length == 4\nend'},
    "php": {
        "phpunit.xml": '<phpunit><testsuites><testsuite name="probe"><file>PathTest.php</file></testsuite></testsuites></phpunit>',
        "PathTest.php": """<?php
class PathTest extends PHPUnit\\Framework\\TestCase {
    public function testEncoding(): void { $this->assertSame("a%2Fb", rawurlencode("a/b")); }
}
""",
    },
    "maven": {
        ".mvn/maven.config": "-Dmaven.repo.local=/usr/share/maven-repo\n",
        "pom.xml": """<project xmlns="http://maven.apache.org/POM/4.0.0">
<modelVersion>4.0.0</modelVersion><groupId>example</groupId><artifactId>probe</artifactId>
<version>1.0</version><properties><maven.compiler.release>17</maven.compiler.release></properties>
<dependencies><dependency><groupId>junit</groupId><artifactId>junit</artifactId>
<version>4.13.2</version><scope>test</scope></dependency></dependencies>
<build><plugins>"""
        + "".join(
            f"<plugin><artifactId>maven-{name}-plugin</artifactId><version>{version}</version></plugin>"
            for name, version in (
                ("resources", "3.3.0"),
                ("compiler", "3.10.1"),
                ("surefire", "2.22.3"),
            )
        )
        + "</plugins></build></project>",
        "src/test/java/ProbeTest.java": """import org.junit.*;
public class ProbeTest {
    @Test public void path() { Assert.assertEquals("b", java.nio.file.Path.of("a/b").getFileName().toString()); }
}
""",
    },
    "dotnet": {
        "probe.csproj": """<Project Sdk="Microsoft.NET.Sdk">
  <PropertyGroup><TargetFramework>net10.0</TargetFramework><OutputType>Exe</OutputType></PropertyGroup>
  <Target Name="Probe" AfterTargets="VSTest" DependsOnTargets="Build">
    <Exec Command="dotnet &quot;$(TargetPath)&quot;" />
  </Target>
</Project>""",
        "Program.cs": """if(System.Uri.EscapeDataString("a/b") != "a%2Fb") return 1;
System.Console.WriteLine("C# probe passed"); return 0;""",
        "NuGet.Config": "<configuration><packageSources><clear/></packageSources></configuration>",
    },
}
FIXTURES["pytest"] = FIXTURES["python"]
FIXTURES["node"] = FIXTURES["npm"]
