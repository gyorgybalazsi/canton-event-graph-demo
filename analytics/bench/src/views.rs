//! `ticket-bench views`: a spike. Could SurrealDB's own time-series features
//! replace the analytics daemon and its Delta tables for the ticket charts?
//!
//! SurrealDB 4 keeps a *pre-computed table view* (`DEFINE TABLE … AS SELECT
//! … GROUP BY`) up to date as records are written: the per-day rows the
//! ticket plugins write to Delta, but kept by the database itself. This
//! loads the same made-up purchases as `ticket-bench surreal`, in the
//! syncer's shape, in one of two ways (run each in its own process):
//!
//! - plain: the syncer's tables only, as today, then the views defined on
//!   the loaded ledger;
//! - `--with-views`: the views defined before the load, so every write
//!   keeps them up to date.
//!
//! It times:
//!
//! 1. **Load** into each, one transaction per batch in order, as the syncer
//!    writes: what the views cost the syncer.
//! 2. **Charts** read from the views (per day, per week, and the week summed
//!    from the day view), against the same numbers from the raw records.
//! 3. **Backfill**: defining the views on the already-loaded `plain`
//!    database, what adopting them on an existing ledger costs.
//! 4. **Replay**: the syncer rewrites records it has already written
//!    (`UPSERT … MERGE`) after a restart; the views must not count them twice.
//!
//! Every chart is cross-checked against the raw `GROUP BY`.

use std::time::Instant;

use anyhow::{Context, Result, bail, ensure};
use canton_analytics::source::{self, Connection, Db, UserLevel};

use crate::surreal::{
    BANK, OFFSETS_PER_PURCHASE, RECORDS_PER_PURCHASE, SCHEMA, SURREAL_DAYS, SURREAL_WEEKS,
    first_difference, party_row, purchases_sql, same,
};
use crate::{Calendar, purchase};

/// The rows the Accepts feed: each accepted ticket offer, with its offer's
/// price looked up by the target contract id, as the plugins' query does.
const SOURCE: &str = "FROM exercised \
    WHERE choice_name = 'Accept' AND template.entity_name = 'TicketOffer'";
const PRICE: &str = "<float> type::record('created', target_contract_id).create_arguments.price";

/// The views: one row per UTC day, and one per Monday-to-Sunday week, with
/// the day's first and last offset for the explorer's click-through.
fn views() -> String {
    format!(
        "DEFINE TABLE ticket_day TYPE NORMAL AS SELECT \
            time::floor(transaction_effective_at, 1d) AS day, \
            count() AS agreements, math::sum({PRICE}) AS value, \
            math::min(offset) AS first_offset, math::max(offset) AS last_offset \
         {SOURCE} GROUP BY day;
         DEFINE TABLE ticket_week TYPE NORMAL AS SELECT \
            time::floor(transaction_effective_at + 3d, 1w) - 3d AS week, \
            count() AS agreements, math::sum({PRICE}) AS value \
         {SOURCE} GROUP BY week;"
    )
}

/// What the dashboard would ask: a few hundred rows, ordered.
const VIEW_DAYS: &str = "SELECT time::unix(day) AS period, agreements, value \
    FROM ticket_day ORDER BY period;";
const VIEW_WEEKS: &str = "SELECT time::unix(week) AS period, agreements, value \
    FROM ticket_week ORDER BY period;";
/// Weeks summed from the day view, so one view serves both switches.
const VIEW_WEEKS_FROM_DAYS: &str = "\
SELECT period, math::sum(agreements) AS agreements, math::sum(value) AS value FROM ( \
    SELECT time::unix(time::floor(day + 3d, 1w) - 3d) AS period, agreements, value \
    FROM ticket_day) GROUP BY period ORDER BY period;";
/// The headline figures above a chart: totals to date.
const VIEW_TOTALS: &str = "SELECT math::sum(agreements) AS agreements, math::sum(value) AS value \
    FROM ticket_day GROUP ALL;";
const RAW_TOTALS: &str = "SELECT count() AS agreements, math::sum(price) AS value FROM ( \
    SELECT <float> type::record('created', target_contract_id).create_arguments.price AS price \
    FROM exercised WHERE choice_name = 'Accept' AND template.entity_name = 'TicketOffer' \
) GROUP ALL;";

/// Times each read query this many times, and reports the best and the first.
const REPEATS: usize = 5;

pub struct Args {
    pub url: String,
    pub namespace: String,
    pub user: String,
    pub pass: String,
    pub rows: i64,
    pub batch: i64,
    /// Define the views before loading; otherwise load plain and backfill.
    pub with_views: bool,
}

type Period = (i64, i64, f64);

pub async fn run(a: Args) -> Result<()> {
    ensure!(a.rows > 0, "--rows must be at least 1");
    ensure!(a.batch > 0, "--batch must be at least 1");
    println!(
        "views spike: {} purchases ({} transactions, {} records and links), {} purchases per \
         transaction, at {}",
        a.rows,
        OFFSETS_PER_PURCHASE * a.rows,
        RECORDS_PER_PURCHASE * a.rows,
        a.batch,
        a.url
    );
    let calendar = Calendar::new(a.rows);
    if a.with_views {
        with_views(&a, &calendar).await
    } else {
        plain(&a, &calendar).await
    }
}

/// Today's shape: load without views, time the raw `GROUP BY`, then define
/// the views on the loaded ledger (adopting them on an existing ledger) and
/// read them.
async fn plain(a: &Args, calendar: &Calendar) -> Result<()> {
    let db = connect(a, "plain").await?;
    let t = load(&db, calendar, a.rows, a.batch, false).await?;
    println!(
        "load, plain:      {t:>7.1} s ({:.0} purchases/s)",
        a.rows as f64 / t
    );
    println!("charts (best of {REPEATS}, first run in brackets):");
    let raw_days = timed(&db, "raw GROUP BY, per day", SURREAL_DAYS, 1).await?;
    timed(&db, "raw GROUP BY, per week", SURREAL_WEEKS, 1).await?;
    totals(&db, "raw totals (headline)", RAW_TOTALS, 1).await?;

    let started = Instant::now();
    db.query(views())
        .await?
        .check()
        .context("defining the views on the loaded ledger")?;
    let backfill = started.elapsed().as_secs_f64();
    println!("backfill: defining both views on the loaded ledger took {backfill:.1} s");
    let b_days = timed(&db, "backfilled view, per day", VIEW_DAYS, REPEATS).await?;
    check("backfilled per day", &b_days, &raw_days, a.rows)?;
    println!("  the backfilled day view agrees with the raw records on every day");
    Ok(())
}

/// The views defined before the load, so every write keeps them up to date.
async fn with_views(a: &Args, calendar: &Calendar) -> Result<()> {
    let db = connect(a, "views").await?;
    let t = load(&db, calendar, a.rows, a.batch, true).await?;
    println!(
        "load, with views: {t:>7.1} s ({:.0} purchases/s)",
        a.rows as f64 / t
    );
    println!("charts (best of {REPEATS}, first run in brackets):");
    let raw_days = timed(&db, "raw GROUP BY, per day", SURREAL_DAYS, 1).await?;
    let raw_weeks = timed(&db, "raw GROUP BY, per week", SURREAL_WEEKS, 1).await?;
    let raw_totals = totals(&db, "raw totals (headline)", RAW_TOTALS, 1).await?;
    let v_days = timed(&db, "view, per day", VIEW_DAYS, REPEATS).await?;
    let v_weeks = timed(&db, "view, per week", VIEW_WEEKS, REPEATS).await?;
    let v_wfd = timed(
        &db,
        "day view summed by week",
        VIEW_WEEKS_FROM_DAYS,
        REPEATS,
    )
    .await?;
    let v_totals = totals(&db, "view totals (headline)", VIEW_TOTALS, REPEATS).await?;
    check("per day", &v_days, &raw_days, a.rows)?;
    check("per week", &v_weeks, &raw_weeks, a.rows)?;
    check("day view by week", &v_wfd, &raw_weeks, a.rows)?;
    ensure!(
        v_totals.0 == raw_totals.0 && (v_totals.1 - raw_totals.1).abs() <= 0.5,
        "totals differ: view {v_totals:?}, raw {raw_totals:?}"
    );
    let offsets = first_last_offsets(&db).await?;
    println!(
        "  views and raw records agree on every day and week; day view keeps first/last \
         offsets ({offsets})"
    );

    // The syncer rewrites the last batch after a restart.
    let replay_from = (a.rows - a.batch + 1).max(1);
    let started = Instant::now();
    replay(&db, replay_from, a.rows).await?;
    let replay_s = started.elapsed().as_secs_f64();
    let r_days = timed(&db, "view after replay, per day", VIEW_DAYS, 1).await?;
    match check("after replay", &r_days, &raw_days, a.rows) {
        Ok(()) => println!(
            "replay: re-upserting {} Accepts as the syncer does took {replay_s:.2} s; the view \
             still matches",
            a.rows - replay_from + 1
        ),
        Err(e) => println!("replay: the view NO LONGER matches after a replay: {e}"),
    }
    Ok(())
}

async fn connect(a: &Args, database: &str) -> Result<Db> {
    // An in-process database has no users to sign in as.
    let local = a.url.starts_with("mem://") || a.url.starts_with("surrealkv://");
    source::connect(&Connection {
        url: a.url.clone(),
        namespace: a.namespace.clone(),
        database: database.into(),
        username: if local { String::new() } else { a.user.clone() },
        password: a.pass.clone(),
        user_level: UserLevel::Root,
    })
    .await
    .with_context(|| format!("could not connect to SurrealDB at {}", a.url))
}

/// Loads purchases `1..=rows` in order, `batch` per transaction, as the
/// syncer writes (one transaction at a time); returns seconds.
async fn load(
    db: &Db,
    calendar: &Calendar,
    rows: i64,
    batch: i64,
    with_views: bool,
) -> Result<f64> {
    db.query(SCHEMA).await?.check()?;
    if with_views {
        db.query(views())
            .await?
            .check()
            .context("defining the views")?;
    }
    let mut parties = std::collections::BTreeSet::from([BANK.to_string()]);
    for n in 1..=rows {
        let p = purchase(calendar, n);
        parties.insert(p.buyer);
        parties.insert(p.organizer);
    }
    let parties: Vec<String> = parties.iter().map(|p| party_row(p)).collect();
    db.query(format!(
        "INSERT INTO party [{}] RETURN NONE;",
        parties.join(",")
    ))
    .await?
    .check()?;
    let started = Instant::now();
    let mut from = 1;
    while from <= rows {
        let to = rows.min(from + batch - 1);
        let sql = format!("BEGIN;\n{}COMMIT;", purchases_sql(calendar, from, to));
        db.query(sql)
            .await?
            .check()
            .with_context(|| format!("loading purchases {from} to {to}"))?;
        from = to + 1;
    }
    let seconds = started.elapsed().as_secs_f64();
    db.query("UPSERT sync_state:stream CONTENT { last_offset: $offset }")
        .bind(("offset", OFFSETS_PER_PURCHASE * rows))
        .await?
        .check()?;
    Ok(seconds)
}

/// Rewrites the Accepts of purchases `from..=to` the way the syncer writes
/// a record (`UPSERT $id MERGE $data`), unchanged.
async fn replay(db: &Db, from: i64, to: i64) -> Result<()> {
    let first = OFFSETS_PER_PURCHASE * from;
    let last = OFFSETS_PER_PURCHASE * to;
    db.query(format!(
        "BEGIN;
         LET $rows = (SELECT * FROM exercised:[{first}, 0]..=[{last}, 0] \
             WHERE choice_name = 'Accept');
         FOR $r IN $rows {{ UPSERT $r.id MERGE $r RETURN NONE; }};
         COMMIT;"
    ))
    .await?
    .check()
    .context("replaying")?;
    Ok(())
}

/// Runs `sql` `repeats` times; prints the best and the first time; returns
/// the last result's periods.
async fn timed(db: &Db, name: &str, sql: &str, repeats: usize) -> Result<Vec<Period>> {
    let mut best = u128::MAX;
    let mut first = 0;
    let mut out = Vec::new();
    for i in 0..repeats {
        let started = Instant::now();
        let mut r = db
            .query(sql)
            .await?
            .check()
            .with_context(|| name.to_string())?;
        let period: Vec<i64> = r.take("period")?;
        let agreements: Vec<i64> = r.take("agreements")?;
        let value: Vec<f64> = r.take("value")?;
        let micros = started.elapsed().as_micros();
        if i == 0 {
            first = micros;
        }
        best = best.min(micros);
        out = period
            .into_iter()
            .zip(agreements)
            .zip(value)
            .map(|((p, a), v)| (p, a, v))
            .collect();
    }
    println!(
        "  {name:<32} {:>9.2} ms ({:.2} ms), {} rows",
        best as f64 / 1000.0,
        first as f64 / 1000.0,
        out.len()
    );
    Ok(out)
}

async fn totals(db: &Db, name: &str, sql: &str, repeats: usize) -> Result<(i64, f64)> {
    let mut best = u128::MAX;
    let mut first = 0;
    let mut out = (0, 0.0);
    for i in 0..repeats {
        let started = Instant::now();
        let mut r = db
            .query(sql)
            .await?
            .check()
            .with_context(|| name.to_string())?;
        let agreements: Vec<i64> = r.take("agreements")?;
        let value: Vec<f64> = r.take("value")?;
        let micros = started.elapsed().as_micros();
        if i == 0 {
            first = micros;
        }
        best = best.min(micros);
        out = (
            agreements.first().copied().unwrap_or(0),
            value.first().copied().unwrap_or(0.0),
        );
    }
    println!(
        "  {name:<32} {:>9.2} ms ({:.2} ms)",
        best as f64 / 1000.0,
        first as f64 / 1000.0
    );
    Ok(out)
}

fn check(name: &str, view: &[Period], raw: &[Period], rows: i64) -> Result<()> {
    let total: i64 = view.iter().map(|p| p.1).sum();
    ensure!(
        total == rows,
        "{name}: the view counts {total} agreements, not {rows}"
    );
    for (label, pick) in [
        (
            "agreements",
            (|p: &Period| p.1 as f64) as fn(&Period) -> f64,
        ),
        ("value", |p: &Period| p.2),
    ] {
        let a: Vec<(i64, f64)> = view.iter().map(|p| (p.0, pick(p))).collect();
        let b: Vec<(i64, f64)> = raw.iter().map(|p| (p.0, pick(p))).collect();
        if !same(&a, &b) {
            bail!("{name}: {label} differ: {}", first_difference(&a, &b));
        }
    }
    Ok(())
}

/// The day view's first and last offsets agree with the ledger's ends.
async fn first_last_offsets(db: &Db) -> Result<String> {
    let mut r = db
        .query(
            "SELECT math::min(first_offset) AS lo, math::max(last_offset) AS hi \
             FROM ticket_day GROUP ALL",
        )
        .await?
        .check()?;
    let lo: Vec<i64> = r.take("lo")?;
    let hi: Vec<i64> = r.take("hi")?;
    Ok(format!("{:?} to {:?}", lo.first(), hi.first()))
}
