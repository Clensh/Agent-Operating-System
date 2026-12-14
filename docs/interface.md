# Desktop and remote experience

[Plan](../README.md) · [Runtime](runtime.md) · [Updates](updates.md) · [Validation](validation.md)

## From a desktop to a VPS

The default experience opens the paired T3 environment directly. T3 owns chat, diffs, previews and terminal input. A small **Host** window shows system health, sessions, storage and updates. On a PC it opens from the Xfce panel. On a remote desktop client it opens as a companion web app over a private connection. Keep both useful independently so a T3 update cannot hide recovery status.

| Connection | Best use | Behavior |
| --- | --- | --- |
| [T3 Connect or a private T3 connection](https://t3.codes/docs/remote-access) | Daily work from a computer or phone | Render locally. Stream the thread and terminal. Keep source and running jobs on the VPS. |
| Private network or SSH tunnel to Host | Resource controls, disk inspection and recovery | Serve one small responsive page from the Rust service through an authenticated gateway. Require separate operator authorization for changes. |
| [Xpra desktop over SSH](https://xpra.org/manual) | A full graphical Linux desktop or individual GUI tools | Start a separate Xfce display for the user when requested. Reattach to the same display after disconnect. Stop it on explicit logout. |

T3 pairing grants no automatic access to the Host console or graphical session. Bind internal services to loopback or Unix sockets. Show connection instructions for a private network and an SSH tunnel. Do not expose a raw desktop port to the internet.

## Host window

Example with illustrative values during a busy session.

~~~text
Berlin VPS     Connected · 34 ms                 Open T3   Open desktop
─────────────────────────────────────────────────────────────────────
Overview      1 build running     1 needs input     1 build queued
Sessions
Storage       Project        Current work             CPU       RAM
Updates       storefront     Running tests          3 cores   5.2 GiB
Settings      billing        Awaiting approval           —    320 MiB
              docs           Queued · memory limit       —          —

              48 GiB reclaimable                       Review storage
              OS update ready · waiting for 1 build      View blockers
~~~

- **Visual design.** One narrow navigation rail, a single live table and a status line. Use a neutral light or dark surface, readable system type, tabular numbers and text labels beside status colors. Keep rows stable while values change. Use keyboard navigation, visible focus, reduced motion and a single column on phones.
- **Actionable state.** Clicking a queued job explains the limiting resource and its place in line. Storage shows physical space reclaimable after shared blocks. Updates shows running and staged versions, the reason for waiting and a cancellation button during a reboot countdown.
- **Trustworthy controls.** Separate read access from operator privileges. Require fresh authorization for destructive actions. Show affected jobs before stopping a worker. Make shared desktop sessions view-only until control is explicitly transferred. Disable clipboard, file transfer and device forwarding by default.

## One place to see what needs attention

Open a project row to see its issue, task branch, candidate revision, pending changes, test evidence, review state and remote link. Show the last synchronized revision and timestamp alongside CI. Clear stale green indicators immediately after new edits. Distinguish a local test pass, an approved review and a completed merge.

Group routine retries under the owning job. Notify once when progress depends on a person. For example, if a teammate changes a branch during a push, show both revisions and offer **Compare changes** or **Prepare new branch**. Never default to overwriting the remote branch. A running recovery shows what the system verified and which operation is paused. Redact repository names, paths and diagnostics in locked-screen notifications.

## Real-time behavior

Use one authenticated WebSocket for Host events. Send a scoped snapshot followed by ordered changes with a host boot ID, sequence number and timestamp. Push job transitions immediately. Aggregate resource samples once per second while visible, slow down on battery or hidden tabs and stop sending charts to disconnected clients. Keep a bounded replay buffer. Drop superseded metrics first under backpressure.

On missed heartbeats, show **Reconnecting** and the age of the last sample. Disable mutation controls until current state is known. Reconnect with jittered backoff, resume from the last sequence or fetch a fresh snapshot after a gap or reboot. Deduplicate control requests with persisted request IDs and an expected state version. Never replay raw keystrokes or resubmit a prompt on reconnect. Show an unknown outcome until the host confirms it.

For remote graphics, prioritize input over image quality. Adapt frame rate, resolution and encoding to measured bandwidth and host CPU. Stop rendering when detached. Offer a low-bandwidth text mode and preserve the original desktop session. A link failure alone never declares a machine idle.

## First boot and recovery

1. Pick headless or local desktop. Show supported boot, encryption, isolation and resource features before setup.
2. Enroll the operator, save a recovery method off the machine, then pair T3 and authenticate hosted providers on the host. Expire single-use enrollment links and keep their values out of logs.
3. Open a sample workspace, test reconnect and show the automatic update policy. Provide a persistent **Keep running** control for unattended user work.
4. If pairing fails, keep local console and private SSH recovery available. If the VPS loses all network access, use its provider console. Never open an unauthenticated fallback listener.
