# Merk Scoring Spec

The scoring spec defines every metric Merk publishes, precisely enough that
anyone can recompute any record from chain data and the declared price inputs.

**The spec is the source of truth.** `crates/merk-core` is a reference
implementation. If they disagree, the code is wrong.

## Versions

| Version | Status | File |
|---|---|---|
| v0 | Draft | [v0/spec.md](v0/spec.md) |

Every committed root records the spec version it was computed under. Old
versions are never edited after a root has been committed against them;
changes ship as a new version. See [CHANGELOG.md](CHANGELOG.md).

## Conventions

- Key words MUST, SHOULD, MAY are used as in RFC 2119.
- All amounts are fixed-point integers. No floating point anywhere in scoring.
- "USD" means the declared quote unit (see v0 §3).
