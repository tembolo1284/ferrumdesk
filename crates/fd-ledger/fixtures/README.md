# fd-ledger fixtures

`snapshot-paper/` is a snapshot directory in the layout the desk reads. It
holds paper data only.

The three journals are byte-for-byte copies of riskrt run artifacts, taken
from the riskrt tree on 2026-12-26. riskrt wrote them. Nothing here was
generated or edited by ferrumdesk.

| Fixture | Copied from, under `riskrt/artifacts/` |
| --- | --- |
| `gate-run/maker/riskrt.paper` | `dirac-planck-risk/run-15ry8hme/riskrt-state/maker/riskrt.paper` |
| `gate-run/taker/riskrt.paper` | `dirac-planck-risk/run-15ry8hme/riskrt-state/taker/riskrt.paper` |
| `paper-bridge/paper.riskp` | `paper-bridge/run.ZXVerS/paper.riskp` |

`SHA256SUMS` lists their digests. Check them from this directory with
`sha256sum -c SHA256SUMS`. Never edit a journal. To change a fixture, copy a
new artifact from riskrt and update the digest.
