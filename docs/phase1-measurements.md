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

## 全234作の同一条件比較（12秒）

条件は代表比較と同じ。

- `--proposal-only --auto-nodes --proof-first --nodes 2000000 --ms 12000`
- 6並列、各作品は変更前バイナリ→変更後バイナリの順に実行
- 変更前: `origin/main` `50b2d6b`、変更後: `deepseek-phase1-bounded` `e7ed9b4`
- 出力: `bounded_all_234_12s.csv`, `bounded_all_234_12s_summary.txt`

### 結果サマリ

| 項目 | 変更前 | 変更後 | 差 |
|---|---:|---:|---:|
| 提案あり | 144 / 234 | 144 / 234 | 0 |
| タイムアウト | 0 | 0 | 0 |
| 厳密上界 短縮 | - | 44作 | 44作で短縮、悪化0作、同値190作 |
| 提案手数 短縮 | - | 31作 | 短縮31、悪化0、喪失0、新規獲得0 |
| surplus 減少 | - | 17作 | 増加3作（z034, z045, z168） |
| 公式手順と完全一致 | 34作 | 41作 | +7（9作で一致、2作で不一致へ） |
| wall time 中央値 | 3787.5 ms | 7623.5 ms | 約2.01倍 |
| wall time 平均 | 6014.3 ms | 7474.5 ms | +1460.2 ms（+24.3%） |
| wall time 合計 | 1,407,336 ms | 1,749,022 ms | +341,686 ms（+24.3%） |
| `proposal_search_ms` 中央値 | 2650 ms | 6547 ms | +3897 ms |
| `proposal_search_ms` 合計 | 1,324,565 ms | 1,645,870 ms | +24.3% |

- 短縮44作: z010, z019, z034, z037, z045, z048, z049, z061, z063, z068, z073, z077, z080, z084, z086, z087, z090, z093, z094, z100, z104, z105, z109, z119, z127, z135, z137, z140, z152, z157, z161, z162, z168, z171, z172, z183, z185, z186, z188, z190, z195, z205, z217, z221。
- 提案の成否・stage/reason は全234作で変更前後一致（Complete 144、Search/Deadline 89、Proposal/Rejected 1 = z201）。
- 公式手順一致の内訳: 新たに一致 z068, z077, z093, z100, z119, z127, z137, z152, z183 の9作、不一致へ z073, z188 の2作。
- 提案ありの144作に限った wall time 中央値は 1081.0 ms → 4499.5 ms（+2356 ms）。追加探索を全提案作品で行うため。
- 悪化として観測されたのは、surplus 増加3作（z034, z045, z168）と公式手順一致の喪失2作（z073, z188）のみ。厳密上界・提案手数の悪化、提案喪失は0。
- 時間が100ms超増えた作品は131作、100ms超速くなった作品は0作。改善44作の wall delta 中央値は +1262 ms、未改善190作では +48.5 ms（ただし未改善のうち62作は+3000ms超で、追加探索の上限4秒が効いている）。

### z045 の surplus 2→4 の原因

- 変更前: `strict_dfpn=Upper(31)`、提案31手、surplus=2。
- 変更後: bounded iterative deepening が `Upper(23)` の厳密証明を発見。その strict PV は23手だが、`propose_inner` の `filter_and_truncate_pv_controlled` が末尾の無駄合い（futile interposition）2手を除去し、21手の modulo-mate 提案になった。
- 21手の提案は攻方の駒を B*1g の1回しか使わず、詰み時に手駒が4枚残るため surplus=4。変更前の31手提案は L*8c, B*9d, N*6c, L*8c など複数の攻方 drop を使っており、手駒2枚残り（surplus=2）だった。
- 提案選択は既存どおり「より短い手数を優先」し、同じ手数の場合のみ surplus を比較する。今回の変更後提案は21手（変更前31手）なので、surplus が大きくても短い方を採用した。surplus の計算ミスではなく、より短い厳密証明・modulo 提案へ移った結果。同種の surplus 増加は z034（21→15手, 0→1）と z168（53→47手, 0→1）でも発生している。

## 除外していた vendor テスト4件の実行結果

通常の `vendor_test.sh` が除外していた4件を一時コピーで個別に実行した。

- `dfpn::frontier_arena::tests::round_trip_harvested_positions`
- `dfpn::frontier_arena::tests::distinct_positions_have_distinct_encodings`
- `dfpn::frontier_arena::tests::move_round_trip_on_harvested_positions`
  - 理由: `harvest_all()` が `Z076` を2,000,000ノードの旧グラフソルバで走査するため、CIの通常時間枠では終わらない。
  - 実行結果: 3件まとめて **3 passed, 0 failed**（693.68秒、約11分34秒）。
- `dfpn::frontier_witness::tests::sibling_witnesses_match_independent_legal_move_list`
  - 理由: `vendor/rust-tsume/bench/problems_core.tsv` は外部の非ベンダーコーパスで、リポジトリには空のプレースホルダしかない。
  - 実行結果: 本来のコーパスは入手できないため、`refs.json` の234 SFEN を3列目に置いた一時 `problems_core.tsv` で実行し、**1 passed, 0 failed**（0.10秒）。公式コーパスそのものではない点に注意。
