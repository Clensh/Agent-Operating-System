"""Offline language projects for the slower on-host release check."""

FIXTURES = {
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
    "go": {
        "go.mod": "module example.test/probe\ngo 1.22\n",
        "url_test.go": """package probe
import ("testing"; "net/url")
func TestEscape(t *testing.T) { if url.PathEscape("a/b") != "a%2Fb" { t.Fatal("unescaped path") } }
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
