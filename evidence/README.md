# Evidence

Testnet only. Nothing here is a proof that an upgrade is safe; it records what was done and read.

## Start here (authoritative files)
| File | What it is |
|---|---|
| `p5/s7_transactions.tsv` | The two real transactions (upload, upgrade): hash, status, ledger |
| `p5/s2_live_before.txt` | Live read of the vault before the upgrade |
| `p5/s7_live_after.txt` | Live read of the vault after the upgrade |
| `p5/s8_live_before_submission.txt` | Later read-only re-check (2026-12-19, ledger 6339938) |
| `p5/s4_cli_compatible/` | The UpgradeProof CLI report for the candidate that was deployed (`report.md` is the readable one; `raw.txt` is the full unclassified recording, kept for completeness) |

## Supporting
| Path | What it is |
|---|---|
| `p5/s1_x5_offline_rerun.txt`, `p5/s6_write_log.txt` | Offline test re-run against the snapshot before writing (4 tests pass), and the log of the write step |
| `x5/snapshot.json`, `x5/snapshot_manifest.tsv`, `x5/snapshot_log.txt` | The saved pre-upgrade snapshot of the testnet vault (2026-12-16). A **historical local copy**, not live state |
| `x5/seed_log.txt`, `x5/transactions.tsv`, `x5/manifest.env` | How the vault was seeded and the public addresses and IDs used |
| `x5/observed_testnet.txt`, `x5/regression_x1_to_x5.txt` | Observed testnet values, and test output from the earlier regression run |

## Notes
- Only the compatible candidate was deployed. Defective candidates were never deployed.
- Earlier snapshot attempts that were interrupted or incomplete are not included here; the working record is kept privately.
- Testnet may be reset, so the IDs may stop resolving.
