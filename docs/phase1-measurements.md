# 綾詰 Phase 1 測定記録: bounded shortest-mate search

## 条件

- ブランチ: `deepseek-phase1-bounded`（`origin/main` `50b2d6b` から分岐）
- 比較対象: `origin/main` `50b2d6b` のリリースバイナリ
- 探索条件: `--proposal-only --auto-nodes --proof-first --nodes 2000000 --ms 12000`
- 公式解答は探索中に使用せず、探索終了後の一致判定にのみ使用。
- 12秒比較は3並列で実行。`search_ms` は `proposal_search_ms`、`wall` はプロセス全体の壁時計。
- 変更前後で同じ予算・同じ入力・同じフラグを使用。

## 変更内容

### 1. `BoundedStrictProver::prove_shortest_within`

`vendor/rust-tsume/src/shortest.rs` に、厳密詰み空間の最短優先反復深化を追加した。

- 奇数手数 `1, 3, 5, ...` を昇順に `prove_within` 相当で検査する。
- 同じ `BoundedStrictProver` の永続 TT と `SharedBounds` をホライズン間で再利用する。
- `DisprovenWithin` は「その手数以内に厳密詰みが存在しない」証明としてのみ扱い、名目上の不詰めへ変換しない。
- 最初に証明できたホライズンで、独立検証済みの `ProofDag` と PV を返す。
- 途中で `Unknown`、停止理由、検証失敗が発生した場合は証明を返さず `Incomplete` とする。未証明のホライズンを最短詰みとみなさない。

### 2. proof-first への統合

`src/compose.rs` の `derive_diagnosed_inner` で、proof-first の初期証明 DAG を検証した後、残り予算の範囲で bounded iterative deepening を実行する。

- 短い証明を採用するのは、再度 `verify_proof_dag_covering` で独立検証でき、かつ元の `upper_bound` より厳密に短い場合のみ。
- 元の証明戦略と PV は `alternate` として保持し、代表抽出と `shorten_clean` を新旧両方の戦略に対して行う。これにより、短い厳密証明が TailV1 の短い clean path を失わせない。
- 追加探索は無制限に残り時間を消費しない。時間上限は `clamp(ms / 3, 100, 4000)` ms、`--auto-nodes` なしの場合は残りノードの 1/3 を上限とする。上限到達時は元の証明を維持する。

## 代表12秒比較（`origin/main` `50b2d6b` → 本ブランチ）

`strict` は `strict_dfpn=Upper(N)`、`plies` は提案手数、`surplus` は駒余り、`match` は公式手順との完全一致（事後照合）。

| 作品 | 変更前 strict | 変更後 strict | 変更前 plies / surplus | 変更後 plies / surplus | 変更前 search_ms | 変更後 search_ms |
|---|---:|---:|---:|---:|---:|---:|
| z003 | Upper(19) | Upper(19) | 17 / 0 | 17 / 0 | 222 | 708 |
| z010 | Upper(21) | **Upper(19)** | 19 / 0 | 19 / 0 | 9 | 24 |
| z048 | Upper(33) | **Upper(23)** | 29 / 3 | 23 / 0 | 32 | 151 |
| z086 | Upper(27) | **Upper(25)** | 17 / 1 | 17 / 1 | 98 | 489 |
| z130 | Upper(49) | Upper(49) | 49 / 0 | 49 / 0 | 1681 | 5689 |
| z190 | Upper(19) | **Upper(13)** | 13 / 0 | 13 / 0 | 32 | 52 |
| z002 | Upper(111) | Upper(111) | 111 / 1 | 111 / 1 | 600 | 4600 |
| z008 | Upper(81) | **Upper(65)** | 81 / 8 | 65 / 0 | 765 | 4451 |
| z063 | Upper(35) | **Upper(31)** | 35 / 8 | 31 / 8 | 680 | 1128 |
| z045 | Upper(31) | **Upper(23)** | 31 / 2 | 21 / 4 | 1457 | 2468 |
| z144 | Upper(25) | Upper(25) | 25 / 1 | 25 / 1 | 1468 | 5468 |
| z177 | Upper(9) | Upper(9) | 7 / 0 | 7 / 0 | 77 | 99 |
| z082 | Upper(11) | Upper(11) | 9 / 0 | 9 / 0 | 14 | 77 |
| z011 | Upper(27) | Upper(27) | 27 / 0 | 27 / 0 | 17 | 4020 |

- 14作品中7作品で厳密上界が短縮された（z010, z048, z086, z190, z008, z063, z045）。
- z130, z002, z144, z011 は上限内で短縮できなかったが、時間上限により追加探索は約4〜5.7秒で打ち切られた（変更前の無制限版では12秒を使い切っていた）。
- 短縮できた場合も、独立検証と提案リプレイの条件を満たさない場合は採用しない。
- 全件の再測定（234作）は未実施。必要になった時点で別途実行する。

## 受け入れ確認

- `cargo fmt --check`: pass
- `cargo clippy --offline --locked --all-targets -- -D warnings`: pass
- `cargo test --offline --locked --release`: pass
- `python3 -m unittest discover -s bench`: 15 tests OK
- vendor `rust-tsume` tests（一時コピー、既知の4テスト除外）: **115 passed, 0 failed, 3 ignored, 4 filtered out**
  - 追加した bounded shortest テスト2件を含む。ベース `50b2d6b` の113件 + 追加2件。
