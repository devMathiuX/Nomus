# 1. Record architecture decisions

- Status: accepted
- Date: 2026-12-17

## Context

Nomus is maintained largely autonomously. Significant decisions need a durable record of
what was decided and why, so later changes can be made deliberately.

## Decision

We keep Architecture Decision Records in `docs/adr/NNNN-title.md`, one per decision, using
this short format (context, decision, consequences). ADRs are immutable once accepted;
a later ADR supersedes an earlier one.

## Consequences

Every PR that changes architecture, dependencies, file formats or public behaviour adds
or updates an ADR.
