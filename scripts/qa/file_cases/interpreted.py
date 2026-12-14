"""Independent programs for the disposable file workload. __N__ is an integer."""

PYTHON = r"""
print("ready", flush=True)
assert input() == "go"
for i in range(__N__):
    name = f"item-{i}"
    data = name + "\n"
    with open(name, "x") as f:
        f.write(data)
    with open(name) as f:
        assert f.read() == data
print("done", flush=True)
import sys
assert sys.stdin.read() == ""
"""

JS = r"""
const fs = require("node:fs");
fs.writeSync(1, "ready\n");
const signal = new Uint8Array(3);
if (fs.readSync(0, signal) !== 3 || String.fromCharCode(...signal) !== "go\n") throw Error("go");
for (let i=0; i<__N__; i++) {
    const name = "item-" + i, text = name + "\n";
    fs.writeFileSync(name, text);
    if (fs.readFileSync(name, "utf8") !== text) throw Error(name);
}
fs.writeSync(1, "done\n");
if (fs.readFileSync(0, "utf8") !== "") throw Error("expected EOF");
"""

BASH = r"""
set -eu
printf 'ready\n'
read -r signal
[[ $signal = go ]]
for ((i=0;i<__N__;i++)); do
    name=item-$i
    printf '%s\n' "$name" >"$name"
    IFS= read -r value <"$name"
    [[ $value = "$name" ]]
done
printf 'done\n'
! read -r extra
"""

ELIXIR = r"""
IO.puts("ready")
"go\n" = IO.gets("")
Enum.each(0..(__N__-1), fn i ->
  name = "item-#{i}"
  data = name <> "\n"
  File.write!(name, data)
  ^data = File.read!(name)
end)
IO.puts("done")
:eof = IO.gets("")
"""

LUA = r"""
print("ready")
io.flush()
assert(io.read() == "go")
for i=0,__N__-1 do
    local name = "item-" .. i
    local f = assert(io.open(name, "w"))
    assert(f:write(name, "\n"))
    assert(f:close())
    f = assert(io.open(name, "r"))
    assert(f:read("a") == name .. "\n")
    assert(f:close())
end
print("done")
io.flush()
assert(io.read() == nil)
"""

PHP = r"""<?php
fwrite(STDOUT, "ready\n");
if (fgets(STDIN) !== "go\n") exit(1);
for ($i=0; $i<__N__; $i++) {
    $name = "item-" . $i;
    $data = $name . "\n";
    if (file_put_contents($name, $data) !== strlen($data)) exit(2);
    if (file_get_contents($name) !== $data) exit(3);
}
fwrite(STDOUT, "done\n");
if (fgets(STDIN) !== false) exit(4);
"""

PERL = r"""
use strict;
use warnings;
$| = 1;
print "ready\n";
die unless <STDIN> eq "go\n";
for my $i (0..(__N__-1)) {
    my $name = "item-$i";
    open my $out, ">", $name or die $!;
    print $out "$name\n" or die $!;
    close $out or die $!;
    open my $in, "<", $name or die $!;
    die unless <$in> eq "$name\n";
    close $in or die $!;
}
print "done\n";
die if defined <STDIN>;
"""

RUBY = r"""
STDOUT.sync = true
puts "ready"
raise unless STDIN.gets == "go\n"
__N__.times do |i|
    name = "item-#{i}"
    data = name + "\n"
    File.write(name, data)
    raise unless File.read(name) == data
end
puts "done"
raise unless STDIN.gets.nil?
"""
