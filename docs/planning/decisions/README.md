# Architecture Decision Records

ADRs capture decisions that shape the system — the ones that are expensive
to reverse and that future contributors will ask "why?" about.

## Convention

- One file per decision: `NNNN-short-title.md`, numbered sequentially.
- Status header: `Proposed` → `Accepted` / `Superseded by NNNN` / `Rejected`.
- Sections: **Context**, **Decision**, **Consequences**, **Alternatives
  considered**.
- An accepted ADR is immutable — to change a decision, write a new ADR that
  supersedes it, and update the old one's status.
- ADRs are referenced from `spec.md` Open Questions and from
  [phase-0.md](../phase-0.md) milestone exits.

## Index

| ADR | Title | Status |
|-----|-------|--------|
| [0001](0001-resource-model.md) | Resource model & registry paradigm | Accepted |
| [0002](0002-persistence-and-manifest.md) | Snapshot persistence & manifest | Accepted |
| [0005](0005-userspace-and-x86-64.md) | x86-64 boot, userspace & process model | Accepted |
| [0006](0006-gui-and-input.md) | GUI architecture, input model & MBP driver order | Accepted |
