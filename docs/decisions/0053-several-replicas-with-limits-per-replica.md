# 0053: Several replicas are supported, and the rate limits stay per replica

**Status:** Accepted (2026-12-19)

## Context

The general limiter, the login limits and the failure counters live in the memory of one server process
([ADR 0039]). With N replicas, a client can make N times each limit, and a restart clears the counters. The example
runs one replica, but the design already counts on several: the startup lock lets them start together, setup tokens,
refresh grace rows and admin save unlocks are kept in Postgres, and the presence feed of M8 relays its events between
replicas through Postgres.

Open points: whether v1 supports more than one replica, whether the login failure counters move into Postgres, and
whether the general limiter stays per replica.

A replica is one more running copy of the same server image (for example `docker compose up --scale gtt=3`, or
several pods), behind one proxy, with one Postgres database.

The project owner decided this.

## Decision

- **v1 supports several replicas.** Every feature that keeps state between requests keeps it in Postgres or works
  per replica by design. New features must do the same.
- **Every rate limit stays per replica**, in memory, as [ADR 0039] built it: the general limiter, the login limits and
  the login failure counters. Nothing moves to Postgres.
- The operator guide says that the limits apply per replica, that N replicas allow up to N times each limit, and that
  a restart clears the counters.

## Consequences

- No request and no login pays for a write to Postgres to count it.
- With N replicas behind a round-robin proxy, a password guesser gets up to N times the attempts before the backoff
  stops them. Each doubling of the backoff halves the rate again, so this is a small gain for the guesser, and most
  home servers run one replica.
- A restart lets a slowed guesser start again. An attacker cannot normally cause a restart.
- Tests of several replicas are still missing ([roadmap § M6](../roadmap.md#m6-pairing-and-session-sync)). M8 must
  test the presence relay with two replicas.

[ADR 0039]: 0039-http-hardening-headers-limits-proxies-rate-limits.md
