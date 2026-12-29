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

Two pauli files, byte-for-byte copies of pauli's own fixtures at pauli
commit `ba40c91`. pauli's `desk_observation fixture --marks` action wrote
them. Their values are fictional and their environment is `fixture`, so the
desk shows them as paper and refuses them in live mode.

| Fixture | Copied from, under `pauli/crates/pauli-submit/fixtures/` |
| --- | --- |
| `pauli/coinbase-accounts.json` | `desk-observation-v1.json` |
| `pauli/coinbase-marks.json` | `desk-marks-v1.json` |

One riskrt file, a byte-for-byte copy of riskrt's own fixture at riskrt
commit `81c3a82`. riskrt's `desk_exposure publish` action wrote it from the
two pauli files above and fictional limits. Its environment is `fixture`
too.

| Fixture | Copied from, under `riskrt/integrations/pauli/fixtures/desk/` |
| --- | --- |
| `riskrt/crypto-exposure.json` | `desk-exposure-v1.json` |

One more pauli file, a byte-for-byte copy of pauli's own fixture at pauli
commit `9ee8d77`. pauli's `desk_observation fixture --history` action wrote
it. It holds fictional open orders and fills for the same fictional
portfolio, and its environment is `fixture` too.

| Fixture | Copied from, under `pauli/crates/pauli-submit/fixtures/` |
| --- | --- |
| `pauli/coinbase-history.json` | `desk-history-v1.json` |

No live file is kept here. Tests that need one build it at run time from the
fictional values.

## Digests

`SHA256SUMS` lists the digests. Check them from this directory with
`sha256sum -c SHA256SUMS`. Never edit a fixture. To change one, copy a new
artifact from its owner and update the digest.
