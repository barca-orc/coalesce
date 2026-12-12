# Answer key

| Case | Failed | Cause | Imports implicate | Hidden from imports | Culprits | Reject | Land | Retry |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| 01-signature-change | `tests/test_close_once.py::test_closed_once` | pr_pair | [101, 102] | none | [[101, 102]] | [102] | [101, 103] | no |
| 02-manifest-missing-entry | `tests/test_manifest.py::test_every_test_file_is_listed` | pr_pair | [201] | 202 | [[201, 202]] | [202] | [201, 203] | no |
| 03-stale-ratchet-baseline | `tests/test_sleep_ratchet.py::test_no_new_sleeps` | stale_base | [301] | none | [[301]] | [301] | [302] | no |
| 04-doc-table-drift | `tests/test_states_doc.py::test_doc_matches_code` | pr_pair | [401] | 402 | [[401, 402]] | [402] | [401, 403] | no |
| 05-stale-pin-list | `tests/pins.test.ts` | pr_pair | [502] | 501 | [[501, 502]] | [502] | [501, 503] | no |
| 06-test-pollution | `tests/test_z_report.py::test_header` | pr_pair | [602] | 601 | [[601, 602]] | [602] | [601] | no |
| 07-schema-name-collision | `tests/test_job_ops.py::test_only_the_index_matches` | pr_pair | [702] | 701 | [[701, 702]] | [702] | [701] | no |
| 08-flake | `tests/test_orders.py::test_close` | flake | none | none | none | none | [801, 802, 803] | yes |
| 09-red-develop-hides-a-real-failure | `tests/test_tax.py::test_with_tax` | develop_red | none | none | none | [902] | [901, 903, 904, 905] | no |
| 09-red-develop-hides-a-real-failure | `tests/test_close_once.py::test_closed_once` | stale_base | [902] | none | [[902]] | [902] | [901, 903, 904, 905] | no |
| 10-runner-difference | `tests/flow.test.ts` | own_failure | [1001] | none | [[1001]] | [1001] | [1002] | no |
| 11-leg-not-run-on-the-pr | `tests/smoke/test_routes.py::test_every_route_has_a_known_upstream` | leg_not_run_on_pr | none | 1101 | [[1101]] | [1101] | [1102] | no |
| 12-empty-shard | `shard-2` | pr_pair | none | 1201, 1202 | [[1201, 1202]] | [1202] | [1201] | no |
