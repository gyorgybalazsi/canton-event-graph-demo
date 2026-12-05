# Analytics benchmark results

Measured numbers for the two ticket analytics benchmarks, kept here to use in
talks and in a click-through demo video. Each run says where and when it was
measured. Add new runs below; don't overwrite old ones.

## The finding in one line

The analytics daemon caught up on a ledger of a million purchases in under half
a minute. After that, each dashboard chart answered in a few milliseconds,
about 1,000 times faster than asking SurrealDB for the same numbers.

## Demo B: from SurrealDB, `just analytics-bench-surreal`

### 100,000 full purchases on György's Mac, 2026-11-25

Whole purchases (see the next run for what that means), on disk (SurrealKV).

| Step | Time | Rate |
|---|---|---|
| Load, 300,000 transactions, 2.5 million records and links | 41.6 s | 2,402 purchases/s |
| Catch-up, 300,000 offsets | 1.4 s | 207,328 offsets/s (69,109 purchases/s) |
| SurrealQL per day / week | 556 / 552 ms | |
| DataFusion per chart | 0–21 ms | |

Cross-check: both gave the same agreements and value for every day and week.

### 20,000 full purchases on a 4-core cloud machine, 2026-11-25

From this run on, each purchase is the demo's whole flow: three transactions
(cash, offer, accept) with every contract, choice, party and link the syncer
writes, 25 records and links in all, so the explorer's Canton view can browse
it. This used an in-memory SurrealDB and a release build.

| Step | Time |
|---|---|
| Load, 60,000 transactions, 500,000 records and links | 56.0 s (357 purchases/s) |
| Catch-up, 60,000 offsets | 0.6 s (about 104,000 offsets/s) |
| SurrealQL per day / week | 313 / 334 ms |
| DataFusion per chart | 3–14 ms |

Loading takes about 17 times longer than the lean shape below, because it
writes about 12 times as many records. The catch-up and query times barely
move, since they read only the accepts and their offers.

### 1 million purchases on György's Mac, 2026-11-25 (lean shape)

In this run's lean shape a purchase was two ledger offsets: the `TicketOffer`
contract was created, then its `Accept` choice was exercised. So 1 million
purchases made 2 million offsets. Nothing else was written: no cash,
agreement, transactions or links. The data was loaded into a SurrealDB of the
benchmark's own, on disk (SurrealKV).

| Step | Time | Rate |
|---|---|---|
| Load into SurrealDB, in the syncer's shape | 53.3 s | 18,751 purchases/s |
| Daemon catch-up from offset 0, both plugins, into Delta tables | 27.2 s | 73,455 offsets/s (36,728 purchases/s) |
| SurrealQL `GROUP BY` over the raw records, per day | 4,744 ms | 365 rows |
| SurrealQL `GROUP BY` over the raw records, per week | 4,699 ms | 53 rows |
| DataFusion over the Delta table, ticket-agreements per day | 4 ms | 365 rows |
| DataFusion, ticket-agreements per week | under 1 ms | 53 rows |
| DataFusion, ticket-value per day | under 1 ms | 365 rows |
| DataFusion, ticket-value per week | under 1 ms | 53 rows |

Cross-check: both gave the same agreements and value for every day and week.

The raw output:

```text
load: 1000000 purchases (2000000 records) into SurrealDB in 53.3 s (18751 purchases/s)
catch-up: the daemon read 2000000 offsets from SurrealDB through 2 plugins into Delta in 27.2 s (73455 offsets/s, 36728 purchases/s); the tables have 1128 rows
head to head: the same numbers from SurrealDB (raw records) and from the Delta tables (one row per day, kept up to date by the plugins)
  SurrealQL, per day:    4744 ms (365 rows)
  SurrealQL, per week:    4699 ms (53 rows)
  DataFusion, ticket-agreements per Day:    4 ms (365 rows)
  DataFusion, ticket-agreements per Week:    0 ms (53 rows)
  DataFusion, ticket-value per Day:    0 ms (365 rows)
  DataFusion, ticket-value per Week:    0 ms (53 rows)
  both give the same agreements and value for every day and week
```

### 20,000 purchases on a 4-core cloud machine, 2026-11-25 (lean shape)

These used an in-memory SurrealDB and a release build, with the plugins from
#24.

| Step | Time |
|---|---|
| Load | 3.3 s (about 6,000 purchases/s) |
| Catch-up, 40,000 offsets | 0.4 s (about 100,000 offsets/s) |
| SurrealQL per day / week | 265 / 304 ms |
| DataFusion per chart | 3–5 ms |

### What the numbers say

- **Catching up is quick.** A daemon started on an existing ledger of a
  million purchases is up to date in under half a minute. After that it reads
  only new offsets, so in live use the delay before a purchase shows up is set
  by the dashboard's lag settings, not by how fast the daemon works.
- **SurrealDB slows down as the ledger grows.** The same chart took about
  0.27 s at 20,000 purchases and 4.7 s at 1 million, roughly in step with the
  ledger. At 10 million it would be around 45–50 s. That figure is an
  extrapolation, not a measurement.
- **The Delta tables don't.** They hold one row per day, which the plugins keep
  up to date, so a chart reads a few hundred rows however big the ledger
  gets: a few milliseconds at most.
- **The gap is about 1,000 times at 1 million purchases**, and it widens as
  the ledger grows.
- **Loading is the syncer's job**, done once as the ledger comes in. The Mac
  loaded about 3 times faster than the cloud machine.

## Demo A: tables only, `just analytics-bench`

### 10 million purchases on a 4-core cloud machine, 2026-11-24

There's no SurrealDB in this one: the made-up rows go straight through the
plugins and the daemon's table writer.

| Step | Time |
|---|---|
| Each plugin, 10 million offsets into its table | about 5 s |
| Each chart afterwards | 6–7 ms |

## Spike C: SurrealDB's own table views, `ticket-bench views` (2026-12-05)

Could SurrealDB 4's time-series features replace the analytics daemon and its
Delta tables for the ticket charts? The feature that fits is the
*pre-computed table view*: `DEFINE TABLE ticket_day AS SELECT … GROUP BY day`,
which SurrealDB keeps up to date on every write to `exercised`, inside the
writing transaction. It holds the same per-day rows the plugins write to
Delta, with the offer's price looked up by the Accept's target contract and
the day's first and last offset for the click-through. A second view holds
the weeks.

Runs on GitHub CI (4 cores, 16 GB), 100,000 full purchases (300,000
transactions, 2.5 million records and links), one transaction per 500
purchases written in order, as the syncer writes. Each figure for a view is
the best of 5 reads; the first read was at most 2 ms slower.

| Step | In memory | On disk (SurrealKV) |
|---|---|---|
| Load, plain | 212 s | 312 s |
| Load, views defined first | 221 s (+4%) | 324 s (+4%) |
| Raw `GROUP BY`, per day / week | 1,660 / 1,669 ms | 2,210 / 2,216 ms |
| Raw totals (headline figures) | 1,564 ms | 1,960 ms |
| **View, per day** (365 rows) | **1.9 ms** | **2.5 ms** |
| **View, per week** (53 rows) | **0.5 ms** | **0.7 ms** |
| Day view summed by week | 2.0 ms | 2.8 ms |
| View totals (headline figures) | 0.4 ms | 0.5 ms |
| Defining both views on the loaded ledger (backfill) | 3.3 s | 4.0 s |
| Replaying 500 Accepts as the syncer does (`UPSERT … MERGE`) | 0.02 s, view unchanged | 0.03 s, view unchanged |

Today's pipeline on the same size and machine type (in memory), from the
same workflow: load 218 s, daemon catch-up 6.1 s, then DataFusion 5–29 ms per
chart (SurrealQL over raw records 2,190 / 1,440 ms).

Every view agreed with the raw `GROUP BY` on every day and week, before and
after the replay, and with a backfill. A probe also showed that deleting an
Accept takes it out of its day.

### What the numbers say

- **Reading a view is as fast as DataFusion over Delta, or faster:** 0.5–2.5 ms
  against 5–29 ms, and about 1,000 times faster than the raw `GROUP BY`. Like
  the Delta table, a view holds one row per day, so it stays this fast as the
  ledger grows.
- **The views cost the syncer about 4% on writes.**
- **Adopting them on an existing ledger is one statement:** 3–4 s at 100,000
  purchases, against the daemon's 5–6 s catch-up. It runs the view's query
  once over every record, so expect roughly 35–45 s at a million (an
  extrapolation, not a measurement).
- **They stay correct under replays and deletes**, and need no offset cursor,
  plugin state, lag settings or second process.

### Where views fall short of the daemon

- A view is one `SELECT … GROUP BY` over one table. A plugin can run any Rust
  over several queries and keep state; analytics that need that (sessions,
  state machines, joins over many hops) still need the daemon, or a
  `DEFINE EVENT` that writes to a table by hand.
- A view refreshes only on writes to its `FROM` table. A value it looks up in
  another table (here the offer's price) is read once, when the Accept is
  written. That's fine on a ledger, where contracts never change.
- Every write to the ledger also writes the views, in the same transaction.
  With several writers at once, rows for the same day would contend; the
  syncer writes one transaction at a time, so this didn't come up here.
- The aggregates live in the syncer's SurrealDB, not in object storage that
  other tools (Spark, DuckDB, BI tools) read.

## For the demo video

Captions that fit on screen:

1. "1 million ticket purchases in SurrealDB"
2. "Analytics daemon catches up: 27 seconds"
3. "Same chart straight from SurrealDB: 4.7 seconds"
4. "From the Delta tables: under 5 milliseconds"
5. "About 1,000 times faster, and the gap grows with the ledger"
6. "Both give the same numbers for every day and week"

Suggested beats:

1. **Terminal:** run `just analytics-bench-surreal 100000`. That size loads in
   seconds, which is better on camera. Show the load, catch-up and head-to-head
   lines as they print, and pause on the head-to-head block.
2. **Cut to a caption card** with the 1-million figures from the table above,
   since that run takes about 1.5 minutes.
3. **Explorer:** `just analytics-tools && just analytics-bench-surreal-db`.
   Open the Dashboard tab, show the column chart, and switch Day ↔ Week. Each
   chart shows its own query time. Clicking a column opens its transactions in
   the Graph tab, which needs the benchmark's SurrealDB this recipe starts.
4. **Close on the one-line finding** above.

Caveats to keep in the narration:

- The data is made up. It follows the demo's ticket model and varies by
  weekday, season and on-sale spikes.
- SurrealQL is timed over raw records and DataFusion over pre-aggregated
  tables. That is the point of the comparison, not an engine-against-engine
  benchmark.
- "1128 rows" in the catch-up line counts rows written, including days
  rewritten at commit boundaries. The tables themselves hold one row per day.
