# fd-ledger fixtures

Two snapshot directories in the layout the desk reads. Both are marked
paper. Nothing here was generated or edited by ferrumdesk, and nothing here
is a real balance.

## snapshot-paper

Three riskrt paper journals, byte-for-byte copies of riskrt run artifacts
taken from the riskrt tree on 2026-12-26. riskrt wrote them.

| Fixture | Copied from, under `riskrt/artifacts/` |
| --- | --- |
| `gate-run/maker/riskrt.paper` | `dirac-planck-risk/run-15ry8hme/riskrt-state/maker/riskrt.paper` |
| `gate-run/taker/riskrt.paper` | `dirac-planck-risk/run-15ry8hme/riskrt-state/taker/riskrt.paper` |
| `paper-bridge/paper.riskp` | `paper-bridge/run.ZXVerS/paper.riskp` |

## snapshot-observation

One pauli observation, a byte-for-byte copy of
`pauli/crates/pauli-submit/fixtures/desk-observation-v1.json` at pauli
commit `762db2d`. pauli's `desk_observation fixture` action wrote it. Its
values are fictional and its environment is `fixture`, so the desk shows it
as paper and refuses it in live mode.

| Fixture | Copied from |
| --- | --- |
| `pauli/coinbase-accounts.json` | `pauli/crates/pauli-submit/fixtures/desk-observation-v1.json` |

No live observation is kept here. Tests that need one build it at run time
from the fictional values.

## Digests

`SHA256SUMS` lists the digests. Check them from this directory with
`sha256sum -c SHA256SUMS`. Never edit a fixture. To change one, copy a new
artifact from its owner and update the digest.
