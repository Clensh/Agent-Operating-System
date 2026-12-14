# Agent OS

<!-- impeccable:product-schema 1 -->

## Platform

web

## Stack

Delegated. Serve a small HTML, CSS and JavaScript console from the Rust host service. Keep static assets local. Use T3 Code for coding sessions and an on-demand Linux desktop for applications.

## Users

The operator runs coding agents from a Mac or browser against a remote VPS. They want to leave work running without supervising every job, then reconnect from a desktop or mobile device.

## Product Purpose

See what the machine is doing, access T3 Code and the full desktop, find code quickly and recover interrupted work. Measure successful work completed under resource pressure.

## Operating Context

A small VPS must share CPU, storage and memory with existing workloads. The operator uses hosted Codex or Claude, Git and GitHub. Connect privately. A laptop disconnect must leave work in place.

## Capabilities and Constraints

Keep desktop sessions off until requested. Show real resource data and actual jobs. Indicate the time of the last good sample on disconnect. Desktop, T3, updates and project data must have explicit degraded states. Never silently discard user work.

## Product Principles

- Make the next useful action obvious.
- Report only measured or verified status.
- Keep routine maintenance quiet and make blocked work explainable.
- Protect project data on every restart.
