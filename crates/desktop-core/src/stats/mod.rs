//! Playtime stats: the chart of a range and the all-time totals (docs/architecture/desktop.md
//! § Stats, [ADR 0022], [ADR 0098]).
//!
//! - [`Stats::playtime`] (`stats_playtime`) splits each session into buckets of whole local days
//!   (days, weeks or months) in the zone the page sends, and sums per game in milliseconds. A day
//!   runs from the first instant of its date to the first instant of the next date, so it is 23, 24
//!   or 25 h long (23.5 or 24.5 h in Lord Howe). The answer names the [`TOP_GAMES`] most played
//!   games of the range, and holds one number per bucket for all other games together. A running
//!   session counts up to `as_of`, read once per call. `imported_seconds` never counts in a bucket
//!   ([ADR 0009]).
//! - [`Stats::totals`] (`stats_totals`) reads the `game_totals` view, the one place that computes a
//!   total. Like the view, it counts ended sessions and `imported_seconds`; the UI adds the running
//!   time from its own clock.
//! - Sessions of soft-deleted games count nowhere, as in the library. Only `stats_playtime` with
//!   the `game_id` of a deleted game shows that game's playtime, for a later trash view.
//!
//! **The session query.** It takes the sessions of the local user that start before the end of the
//! range and end after its start (or still run), from the `(local_user_id, started_at)` index, or
//! the `(game_id, started_at)` index with a game filter. The scan is bounded above by the end of
//! the range, but not below: a tracked session (or one that crash recovery closed) has no maximum
//! length, so a lower bound such as "7 days before `from`" could miss one. The scan therefore reads
//! every older session's row once, at about 100 bytes each: a few thousand rows for years of daily
//! play. Each session is then added to the buckets that it touches, so the work grows with the
//! sessions and not with the days.
//!
//! [ADR 0009]: ../../../docs/decisions/0009-legacy-import-v2-only-with-last-session.md
//! [ADR 0022]: ../../../docs/decisions/0022-time-zones-and-dst-for-stats.md
//! [ADR 0098]: ../../../docs/decisions/0098-stats-over-long-ranges-buckets-and-the-split-per-game.md

mod chart_image;
mod days;

#[cfg(test)]
mod tests;

use std::cmp::Reverse;
use std::collections::HashMap;

use serde::{Deserialize, Serialize};
use sqlx::SqlitePool;

pub use self::chart_image::{MAX_CHART_IMAGE_BYTES, chart_file_name, clean_chart_image};
pub use self::days::{MAX_BUCKETS, MAX_DAYS, MAX_ZONE_NAME_LEN, StatsUnit};
use crate::db;
use crate::error::{CoreError, CoreResult, Entity};
use crate::ids::{GameId, LocalUserId};
use crate::model::Timestamp;
use crate::settings::WeekStart;

/// How many games a chart names. The others are one sum.
pub const TOP_GAMES: usize = 10;

/// The sessions of the local user (`?1`) that overlap `[?3, ?2)`, for every game that is not
/// deleted. See the module documentation for the index it uses.
const ALL_SESSIONS: &str = "SELECT s.game_id, s.started_at, s.ended_at FROM game_session AS s
     JOIN game AS g ON g.id = s.game_id
     WHERE s.local_user_id = ?1
       AND s.started_at < ?2 AND (s.ended_at IS NULL OR s.ended_at > ?3)
       AND g.is_deleted = 0";

/// [`ALL_SESSIONS`] for one game (`?1`), deleted or not, of the local user (`?2`), overlapping
/// `[?4, ?3)`.
const GAME_SESSIONS: &str = "SELECT game_id, started_at, ended_at FROM game_session
     WHERE game_id = ?1 AND local_user_id = ?2
       AND started_at < ?3 AND (ended_at IS NULL OR ended_at > ?4)";

/// What `stats_playtime` is asked for.
#[derive(Debug, Clone, Copy)]
pub struct PlaytimeQuery<'a> {
    /// The first day, `YYYY-MM-DD`, included.
    pub from: &'a str,
    /// The last day, `YYYY-MM-DD`, included. At most [`MAX_DAYS`] days from `from` on.
    pub to: &'a str,
    /// The IANA name of the zone whose days count.
    pub time_zone: &'a str,
    /// How long a bucket is. At most [`MAX_BUCKETS`] of them fit in an answer.
    pub unit: StatsUnit,
    /// The first day of a week. Only [`StatsUnit::Week`] uses it.
    pub week_start: WeekStart,
    /// One game, deleted or not, or every game that is not deleted.
    pub game_id: Option<GameId>,
}

/// The result of `stats_playtime`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub struct PlaytimeStats {
    /// The time a running session counted up to, in epoch milliseconds.
    pub as_of: Timestamp,
    /// The unit of the buckets, as asked.
    pub unit: StatsUnit,
    /// The most played games of the range, at most [`TOP_GAMES`], the longest first. A tie goes to
    /// the smaller ID. A game with no playtime in the range is not here, except the game of the
    /// filter, which is always the only entry.
    pub games: Vec<GamePlaytime>,
    /// How many more games have playtime in the range. Their time is the `other` of each bucket.
    pub other_games: u32,
    /// Every bucket of the range, in order, also those with no playtime.
    pub buckets: Vec<PlaytimeBucket>,
}

/// One game of the ranking.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub struct GamePlaytime {
    pub game_id: GameId,
    /// The milliseconds played in the whole range.
    pub ms: i64,
}

/// The playtime of a day, a week or a month, or of the part of it that is inside the range.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub struct PlaytimeBucket {
    /// The first local date, `YYYY-MM-DD`.
    pub from: String,
    /// The last local date, `YYYY-MM-DD`, included.
    pub to: String,
    /// The milliseconds of each game of `games`, in the same order. The UI rounds only when it
    /// shows them.
    pub values: Vec<i64>,
    /// The milliseconds of all other games together.
    pub other: i64,
}

/// The result of `stats_totals`: every game that is not deleted, and their sum.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub struct StatsTotals {
    pub total_seconds: i64,
    pub session_seconds: i64,
    pub imported_seconds: i64,
    pub games: Vec<GameTotals>,
}

/// One row of the `game_totals` view. `total_seconds = session_seconds + imported_seconds`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub struct GameTotals {
    pub game_id: GameId,
    pub total_seconds: i64,
    /// The ended sessions, summed in milliseconds and then truncated to whole seconds once.
    pub session_seconds: i64,
    /// The legacy playtime with no sessions behind it ([ADR 0009]).
    ///
    /// [ADR 0009]: ../../../docs/decisions/0009-legacy-import-v2-only-with-last-session.md
    pub imported_seconds: i64,
}

/// The stats service (`stats_*`).
#[derive(Debug, Clone)]
pub struct Stats {
    pool: SqlitePool,
    local_user_id: LocalUserId,
}

impl Stats {
    pub(crate) const fn new(pool: SqlitePool, local_user_id: LocalUserId) -> Self {
        Self {
            pool,
            local_user_id,
        }
    }

    /// The playtime of a range, split into buckets and per game (docs/architecture/desktop.md
    /// § Stats).
    ///
    /// # Errors
    ///
    /// `validation.invalid` (with the field) for a bad date, `from > to`, a range over
    /// [`MAX_DAYS`], more than [`MAX_BUCKETS`] buckets (field `unit`), or a zone name that is not
    /// in the time zone database; `game.not_found` for an unknown game.
    pub async fn playtime(&self, query: PlaytimeQuery<'_>) -> CoreResult<PlaytimeStats> {
        self.playtime_as_of(query, db::now()).await
    }

    /// [`playtime`](Self::playtime) with `now` given, for tests.
    pub(crate) async fn playtime_as_of(
        &self,
        query: PlaytimeQuery<'_>,
        now: Timestamp,
    ) -> CoreResult<PlaytimeStats> {
        let from = days::parse_date("from", query.from)?;
        let to = days::parse_date("to", query.to)?;
        let zone = days::parse_time_zone(query.time_zone)?;
        let (runs, edges) = days::buckets(from, to, &zone, query.unit, query.week_start)?;
        let (Some(&range_start), Some(&range_end)) = (edges.first(), edges.last()) else {
            return Err(CoreError::Internal {
                detail: "a stats range without buckets".to_owned(),
            });
        };

        let rows: Vec<(GameId, Timestamp, Option<Timestamp>)> = if let Some(game_id) = query.game_id
        {
            let found: Option<i64> = sqlx::query_scalar("SELECT 1 FROM game WHERE id = ?1")
                .bind(game_id)
                .fetch_optional(&self.pool)
                .await?;
            if found.is_none() {
                return Err(CoreError::not_found(Entity::Game, game_id));
            }
            sqlx::query_as(GAME_SESSIONS)
                .bind(game_id)
                .bind(self.local_user_id)
                .bind(range_end)
                .bind(range_start)
                .fetch_all(&self.pool)
                .await?
        } else {
            sqlx::query_as(ALL_SESSIONS)
                .bind(self.local_user_id)
                .bind(range_end)
                .bind(range_start)
                .fetch_all(&self.pool)
                .await?
        };

        // One sum per bucket for each game that was played.
        let mut per_game: HashMap<GameId, Vec<i64>> = HashMap::new();
        if let Some(game_id) = query.game_id {
            // The game of the filter is in the answer also when it was not played.
            per_game.insert(game_id, vec![0; runs.len()]);
        }
        for (game_id, started_at, ended_at) in rows {
            // A running session counts up to `now`; one that starts after `now` (a clock that
            // moved back) counts nothing.
            let totals = per_game
                .entry(game_id)
                .or_insert_with(|| vec![0; runs.len()]);
            days::add_interval(&edges, totals, started_at, ended_at.unwrap_or(now));
        }
        let ranking = Ranking::new(per_game, query.game_id);

        Ok(PlaytimeStats {
            as_of: now,
            unit: query.unit,
            other_games: u32::try_from(ranking.others).unwrap_or(u32::MAX),
            buckets: runs
                .into_iter()
                .enumerate()
                .map(|(index, (first, last))| PlaytimeBucket {
                    from: days::format_date(first),
                    to: days::format_date(last),
                    values: ranking.top.iter().map(|(_, sums)| sums[index]).collect(),
                    other: ranking.other_sums.get(index).copied().unwrap_or(0),
                })
                .collect(),
            games: ranking.top.into_iter().map(|(game, _)| game).collect(),
        })
    }

    /// The all-time totals of every game that is not deleted, in the order the games were added,
    /// and their sum.
    ///
    /// # Errors
    ///
    /// `internal.database` when the query fails.
    pub async fn totals(&self) -> CoreResult<StatsTotals> {
        let rows: Vec<(GameId, i64, i64, i64)> = sqlx::query_as(
            "SELECT t.game_id, t.session_ms / 1000, t.imported_seconds, t.total_seconds
             FROM game_totals AS t
             JOIN game AS g ON g.id = t.game_id
             WHERE g.is_deleted = 0
             ORDER BY g.created_at, g.id",
        )
        .fetch_all(&self.pool)
        .await?;
        let mut totals = StatsTotals {
            total_seconds: 0,
            session_seconds: 0,
            imported_seconds: 0,
            games: Vec::with_capacity(rows.len()),
        };
        for (game_id, session_seconds, imported_seconds, total_seconds) in rows {
            totals.total_seconds = totals.total_seconds.saturating_add(total_seconds);
            totals.session_seconds = totals.session_seconds.saturating_add(session_seconds);
            totals.imported_seconds = totals.imported_seconds.saturating_add(imported_seconds);
            totals.games.push(GameTotals {
                game_id,
                total_seconds,
                session_seconds,
                imported_seconds,
            });
        }
        Ok(totals)
    }
}

/// The games of a range, ranked: the named ones with their sums per bucket, and the rest together.
struct Ranking {
    top: Vec<(GamePlaytime, Vec<i64>)>,
    /// How many games `other_sums` holds.
    others: usize,
    /// One sum per bucket, or empty when there are no other games.
    other_sums: Vec<i64>,
}

impl Ranking {
    /// Ranks by the time in the range, the longest first, then by ID. A game with no time is
    /// dropped, except `always`.
    fn new(per_game: HashMap<GameId, Vec<i64>>, always: Option<GameId>) -> Self {
        let mut top: Vec<(GamePlaytime, Vec<i64>)> = per_game
            .into_iter()
            .map(|(game_id, sums)| {
                let ms = sums.iter().fold(0_i64, |sum, &ms| sum.saturating_add(ms));
                (GamePlaytime { game_id, ms }, sums)
            })
            .filter(|(game, _)| game.ms > 0 || Some(game.game_id) == always)
            .collect();
        top.sort_unstable_by_key(|(game, _)| (Reverse(game.ms), game.game_id));
        let rest = top.split_off(top.len().min(TOP_GAMES));
        let others = rest.len();
        let other_sums = rest
            .into_iter()
            .map(|(_, sums)| sums)
            .reduce(|mut all, sums| {
                for (sum, ms) in all.iter_mut().zip(sums) {
                    *sum = sum.saturating_add(ms);
                }
                all
            })
            .unwrap_or_default();
        Self {
            top,
            others,
            other_sums,
        }
    }
}
