# Performance

How fast Linder opens big folders, and how that was measured. Numbers are from a release build in a virtual machine with
a software renderer and no GPU, so real hardware is the same or better.

## Targets (agreed for 0.1.0)

| Target | Result |
|---|---|
| First rows of a 100,000-file folder visible in under 300 ms | **80 ms** |
| Whole folder listed in under 3 s | **2.1 s** |
| Window never blocked for more than 100 ms | Two blocks above it while loading: **108 ms** and **156 ms** |
| Memory proportional to the number of entries | About 360 MB resident at 100,000 entries (roughly 3.6 KB per entry) |
| Thumbnails off the interface thread | Yes (unchanged) |

## What was done

- Measured a folder of 100,000 empty files with the debug log (`linder --debug PATH` reports the time to the first
  rows, list updates over 50 ms, and any time the interface was blocked for over 100 ms).
- Found that while a small folder was loading, each new row was added to the list on its own and the list redid its
  visible rows each time (up to 290 ms per batch). Batches of 8 or more new rows are now applied to lists of up to
  20,000 rows as a single change. First rows went from 205 ms to 80 ms and the worst block from 293 ms to 156 ms.

## What is left

The last two steps of loading a folder rebuild the whole list at once, which costs about 1.3 µs per entry, so folders above
roughly 75,000 entries block the window for slightly over 100 ms during those steps. Rebuilding in smaller pieces would
cost more in total; it is listed in [known-issues.md](known-issues.md).

## Repeating the measurement

```
mkdir /tmp/perf && cd /tmp/perf && python3 -c "
for i in range(100000): open(f'file-{(i*7919)%100000:06d}.txt','w').close()"
cargo run --release -p linder-app -- --debug /tmp/perf     # the log is printed to the terminal and to the log file
```
