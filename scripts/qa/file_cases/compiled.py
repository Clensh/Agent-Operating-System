"""Compiled programs for the disposable file workload. __N__ is an integer."""

C = r"""
#include <stdio.h>
#include <string.h>
int main(void) {
    char cmd[64], name[64], data[80], buf[80];
    puts("ready"); fflush(stdout);
    if (!fgets(cmd, sizeof(cmd), stdin) || strcmp(cmd, "go\n")) return 1;
    for (int i=0; i<__N__; i++) {
        snprintf(name, sizeof(name), "item-%d", i);
        snprintf(data, sizeof(data), "%s\n", name);
        FILE *out = fopen(name, "w");
        if (!out || fputs(data, out) < 0 || fclose(out)) return 2;
        FILE *in = fopen(name, "r");
        if (!in || !fgets(buf, sizeof(buf), in) || strcmp(buf, data) || fclose(in)) return 3;
    }
    puts("done"); fflush(stdout);
    return getchar()==EOF ? 0 : 4;
}
"""

CXX = r"""
#include <fstream>
#include <iostream>
#include <string>
int main() {
    std::cout << "ready" << std::endl;
    std::string input;
    if (!getline(std::cin,input) || input != "go") return 1;
    for (int i=0; i<__N__; ++i) {
        auto name = "item-" + std::to_string(i);
        std::ofstream out(name);
        out << name << '\n';
        out.close();
        if (!out) return 2;
        std::ifstream in(name);
        if (!std::getline(in, input) || input!=name) return 3;
    }
    std::cout << "done" << std::endl;
    if (std::getline(std::cin,input)) return 4;
}
"""

GO = r"""
package main
import ("fmt"; "os")
func main() {
    fmt.Println("ready")
    var line string
    if _,err:=fmt.Scanln(&line); err!=nil || line!="go" {panic("go")}
    for i:=0; i<__N__; i++ {
        name:=fmt.Sprintf("item-%d",i)
        data:=name+"\n"
        if err:=os.WriteFile(name, []byte(data),0600); err!=nil {panic(err)}
        raw,err:=os.ReadFile(name)
        if err!=nil || string(raw)!=data {panic(name)}
    }
    fmt.Println("done")
    if _,err:=fmt.Scanln(&line); err==nil {panic("expected EOF")}
}
"""

RUST = r"""
use std::{io::{self,Write},fs};
fn main() -> io::Result<()> {
    println!("ready");
    io::stdout().flush()?;
    let mut line = String::new();
    io::stdin().read_line(&mut line)?;
    assert_eq!(line,"go\n");
    for i in 0..__N__ {
        let name=format!("item-{i}");
        let data=format!("{name}\n");
        fs::write(&name,&data)?;
        assert_eq!(fs::read_to_string(&name)?,data);
    }
    println!("done");
    io::stdout().flush()?;
    assert_eq!(io::stdin().read_line(&mut line)?, 0);
    Ok(())
}
"""

SWIFT = r"""
import Foundation
import Glibc
print("ready")
fflush(stdout)
precondition(readLine() == "go")
for i in 0..<__N__ {
    let name = "item-\(i)"
    let value = name + "\n"
    try value.write(toFile: name, atomically: false, encoding: .utf8)
    let actual = try String(contentsOfFile: name, encoding: .utf8)
    precondition(actual == value)
}
print("done")
fflush(stdout)
precondition(readLine() == nil)
"""

JAVA = r"""
import java.nio.file.*;
public class FilesTest {
    public static void main(String[] args) throws Exception {
        System.out.println("ready");
        if (System.in.read() != 'g') throw new AssertionError();
        for (int i=0; i<__N__; i++) {
            Path name = Path.of("item-"+i);
            String data = name + "\n";
            Files.writeString(name, data);
            if (!Files.readString(name).equals(data)) throw new AssertionError(name);
        }
        System.out.println("done");
        while (System.in.read() != -1) {}
    }
}
"""

CS = r"""
using System;
using System.IO;
Console.WriteLine("ready");
if (Console.ReadLine()!="go") return 1;
for (var i=0; i<__N__; ++i) {
    var name = $"item-{i}";
    var data = name + "\n";
    File.WriteAllText(name,data);
    if (File.ReadAllText(name)!=data) return 2;
}
Console.WriteLine("done");
return Console.ReadLine()==null ? 0 : 3;
"""

ZIG = r"""
const std = @import("std");
extern "c" fn puts(s: [*:0]const u8) c_int;
extern "c" fn fflush(f: ?*anyopaque) c_int;
extern "c" fn getchar() c_int;
extern "c" fn fopen(path: [*:0]const u8, mode: [*:0]const u8) ?*anyopaque;
extern "c" fn fwrite(buf: [*]const u8, size: usize, n: usize, f: *anyopaque) usize;
extern "c" fn fread(buf: [*]u8, size: usize, n: usize, f: *anyopaque) usize;
extern "c" fn fclose(f: *anyopaque) c_int;
pub fn main() !void {
    _ = puts("ready");
    _ = fflush(null);
    if (getchar() != 'g') return error.Signal;
    for (0..__N__) |i| {
        var path: [64]u8 = undefined;
        var text: [80]u8 = undefined;
        var buf: [80]u8 = undefined;
        const name = try std.mem.printSentinel(&path, "item-{d}", .{i}, 0);
        const data = try std.mem.print(&text, "{s}\n", .{name});
        const out = fopen(name.ptr,"w") orelse return error.Open;
        if (fwrite(data.ptr,1,data.len,out)!=data.len or fclose(out)!=0) return error.Write;
        const input = fopen(name.ptr,"r") orelse return error.Open;
        const n = fread(&buf,1,buf.len,input);
        if (fclose(input)!=0 or !std.mem.eql(u8,buf[0..n],data)) return error.Read;
    }
    _ = puts("done");
    _ = fflush(null);
    while (getchar() >= 0) {}
}
"""
