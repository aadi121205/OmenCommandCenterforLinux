# Is rewriting the daemon in Rust worth it?

**Verdict: yes for memory and footprint, but the rewrite alone does not fix the
CPU use. That comes from the kernel driver.** Measured 2026-12-24 on an OMEN
Transcend 16 (board 8BB3), Ubuntu 26.04, kernel 7.0.0-56.

The bar set for going ahead: the Rust binaries must not use more RAM or CPU than
the Python ones. Both pass.

## Where the CPU time goes

The running Python daemon, "breathing" effect, old driver, over 30 s:

| | CPU ticks | share |
|---|---|---|
| kernel (firmware calls) | 342 | 97 % |
| user space (Python) | 11 | 3 % |

That is 11.8 % of one core, and a different language can only touch the 3 %.
In the old driver every zone write is two firmware (WMI) calls.

## Daemon: Python against Rust

Same fake sysfs, private D-Bus session, 20 s per effect. Fake attribute writes
cost almost nothing, so this is the user-space cost only.

| | Python | Rust |
|---|---|---|
| resident memory (MB) | 33.95 | 5.23 |
| private memory (MB) | 16.56 | 2.56 |
| start-up (ms) | 67.7 | 5.4 |
| CPU, static (ms/s) | 0.00 | 0.00 |
| CPU, breathing (ms/s) | 3.80 | 0.71 |
| CPU, wave (ms/s) | 1.19 | 0.30 |
| CPU, twinkle (ms/s) | 2.21 | 0.52 |
| wake-ups, breathing (/s) | 65.6 | 6.7 |
| `GetState` median (µs) | 125 | 66 |
| binary | interpreter + libraries | 2.1 MB |

The first Rust build woke twice a second while idle (zbus's default async
backend). Using zbus's tokio backend removed that.

## App: Python GTK 4 against Rust GTK 4

Virtual X display, median of three runs. The Rust app has two pages; the Python
one was the installed lighting app, so part of the difference is scope.

| | Python | Rust |
|---|---|---|
| resident memory (MB) | 285 | 246 |
| private memory (MB) | 140 | 111 |
| CPU during start-up (ms) | 554 | 402 |
| CPU, idle (ms/s) | 2.48 | 0.09 |

Most of the memory is GTK and the graphics stack, which no language change
removes.

## Firmware calls: the part that matters

Calculated from the code, **not yet measured on hardware**; upper bounds for an
animated effect:

| setup | firmware calls per second |
|---|---|
| Python daemon, old driver (8 zones + brightness, 8 fps) | about 140 |
| Rust daemon, old driver (4 zones, 6.7 fps) | about 53 |
| Rust daemon, upstream driver (one batched write per frame) | about 8 |

## Measured on the machine after installing

"Breathing" effect, speed 33, 24 logical CPUs, 30 s windows.

| setup | cost |
|---|---|
| Python daemon, old driver | 11.8 % of one core |
| Rust daemon, old driver | 3.7 % of one core |
| Rust daemon, new driver | about 0.6 to 2.8 % of one core |

With the new driver the firmware calls run on kernel workers, so the last figure
is the difference between "breathing" and "static" in daemon plus all kworker
time. It is noisy: two runs gave the two ends of the range. It was taken while
the daemon was still writing to a light bar this laptop does not have.
