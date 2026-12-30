# 綾詰 Phase 1 残りの測定記録

対象は `refs.json` の234作（`[SFEN, 作意のUSI配列]`）。作意は探索後の照合だけに使い、探索には渡していない。
測定は commit `09670de` の `target/release/ayazume` で行った。`main` は変更していない。

## 統一条件（staged pipeline）

`bench/staged.py` を workers=6、`--nodes 2000000 --auto-nodes --proof-first`、`--diversify` で実行した。

```sh
python3 ayazume/bench/staged.py refs.json results \
  --binary ayazume/target/release/ayazume --workers 6 \
  --ms 12000 60000 300000 --diversify
```

- 12秒: 全234作。141作で代表候補を取得。
- 60秒: 未取得93作を再探索（TT 128 MiB、eager 反転）。新規9作、累計150作。
- 300秒: 未取得84作を再探索（TT 256 MiB、eager 元に戻す）。新規32作、累計**182/234作**（目標150作以上）。
- 候補の内訳: Replayed 89、Surplus 93。作意との全手一致は24作。

### 監査結果（`bench/audit_pvs.py`、`--mid --pvs-from PV --level 3`）

| 監査ノード | Included | Undecided | Absent | LengthMismatch | NoProposal |
|---:|---:|---:|---:|---:|---:|
| 50,000 | 34 | 18 | 0 | 130 | 52 |
| 2,000,000 | 39 | 12 | 1 | 130 | 52 |

2M監査の内訳:

- `Included` 39作。300秒枠の新規32作のうち `z187`・`z212` が `Included`。
- `Undecided` 12作。攻方の別手・成り違いなどで公式手順が玉方変同に含まれないもの（`z005, z013, z085, z148, z164, z167, z194, z208` など）と、
  短縮未確定の玉方分岐（`z052, z094, z103, z159`）。
- `Absent` 1作（`z007`）。2Mで `pvs=Complete`、11手順を列挙し、公式手順（23手目 `3b3c+`）は非成り提案 `3b3c` の玉方変同には含まれない。
  `--promotion-lines` では公式手順が `attack-seed` / `attack-line` として一致するため、攻方の成り分岐と確認した。
- `LengthMismatch` 130作（118作が長い、12作が短い）。うち91作が `Surplus` 候補。
- `NoProposal` 52作。公式手数中央値267手（25〜1525手）で、長手数作品が中心。

## 同手数未確定7作の確認

2Mノード監査で `z096, z132, z147, z195` は `Included`（`z147` は Complete 4手順、`z195` は Complete 43手順）。
残る `z052, z094, z103` は8Mノードでも未確定で、公式手順は攻方の別解ではなく玉方分岐だった。

- `z052`: 12手目 `7b6c`、stage=Shorten、total_limit=27（8Mで未確定フォーク21）
- `z094`: 4手目 `G*4c`、stage=Shorten、total_limit=21（1フォーク、約6.3Mノード）
- `z103`: 6手目 `3b2c`、stage=Collect、total_limit=25（1フォーク、8Mノード）

## 手数差の原因調査

### 20秒短縮（`--shorten-ms 20000`）

12秒枠の `LengthMismatch` 102作に12秒探索＋20秒短縮を追加した（`results_shorten/`、2M監査 `audit_shorten_2m.csv`）。

- 102作中、新たに28作が `Included`（`z002, z004, z010, z015, z019, z037, z071, ...`）。
  統一条件の結果と合わせると `Included` は39+28=**67作**。
- 残りは `LengthMismatch` 43、`Undecided` 17、`Absent` 4、`NoProposal` 10（12秒枠で候補なし、60秒枠では取得済み）。
- 60秒＋20秒短縮で残り76作を再探索しても新規 `Included` は0だった（`results_lm/`）。長くすると証明上界が長くなる例もある（例: `z050` 59→97手）。

### 長い提案（118作）

- 公式KIFの手順は厳密な合駒列を含むため、TailV1で無駄合を省いた検証済み候補より長くなることがある。
  例: `z50-1` 59対515、`z092` 53対185、`z025` 45対131、`z020` 41対93。
- 差が+2の31作など、証明上界が最短より長い非最小候補も多い。
  `z003`（19対17）、`z086`（17対15）、`z123`（11対9）、`z177`（9対7）は
  `--refine-ms 20000` がすべて `Kept`、`z003`・`z017` は `--shorten-ms 120000` でも変わらなかった。
- 短縮・洗練は既存の証明木の範囲を超えて別の短い詰みを探すものではなく、探索自体が短い証明を見つけられていない例が残る。

### 短い提案（12作）

公式手順より2手短い例が7作など。エンジンの提案は `strict_dfpn` の上界と再生検査を通過した詰み手順で、
公式KIFの厳密な合駒列・分岐表現との差、または公式手順より短い詰みの発見による。

### z003 の追加改善（TailV1 候補の証明木走査）

z003 の公式17手手順は Strict の最短ではなく、TailV1（無駄合省略）の候補だった。
`BoundedStrictProver` は15手・17手を `DisprovenWithin`、19手を `Proven` と判定し、
`minimize_strict_mate_controlled` も `ExactMinimal 19` を返す。一方、検証済み Strict 証明木を
`--spectrum` で走査すると、駒余りなし・TailV1 検証済みの17手経路（公式手順を含む）が存在した。
従来の代表抽出は solver の Strict PV だけを無駄合省略していたため19手のままだった。

`compose::derive_diagnosed_inner` の代表抽出後に、検証済み証明木の clean path を
ノード予算付きで走査し、現在より短い最長の clean 長だけを候補にする処理を追加した。
候補は同じ長さの `--mid --pvs-from --level 3` 相当の review が予算内で完了し、
`propose` の再生・駒余りなし検査を通った場合だけ採用する。走査・review が未完なら従来候補を保つ。

同一予算（`--proposal-only --auto-nodes --proof-first --nodes 2000000 --ms 12000`）の z003:

| | 提案手数 | 提案 | 2M監査 |
|---|---:|---|---|
| 変更前 | 19 | Surplus/Replayed 19手、Strict上界19 | LengthMismatch（未確定フォークあり） |
| 変更後 | 17 | Replayed 17手・駒余り0、公式手順と完全一致 | Included（Complete、1手順） |

`strict_dfpn=Upper(19)` は変更しない。z086 は25手（Surplus 4）から17手（Surplus 1）になった。
回帰テスト `proof_dag_clean_path_shortens_tailv1_proposal` を追加した。

> 注記: `29b8cc0` の代表短縮には、正しい手順まで短くする不具合があった
> （`z082` は9手が7手、`z011` は27手が19手）。`origin/main`（50b2d6b、`b41261d`
> 「Do not shorten a proposal past a longer defence」）では修正済みであり、
> 本ブランチは `origin/main` をマージして main 側の実装を採用している。
> 上の測定は `29b8cc0` 時点の記録である。

## 探索高速化（品質・意味論を維持）

探索の意味論・検証条件・候補抽出条件は変えず、ホットパスの割り当てと攻撃判定を高速化した。

### 変更内容

- `Search` の `win_here` / `tail` / `collect` で、深さごとに再利用するムーブバッファを使い、
  `checking_moves_into` / `evasion_moves_into` で毎ノードの `Vec` 確保を削減した。
- 防御のブロック重複排除を `HashSet` と追加 `Vec` の確保から、既存の並びを保つ in-place 分割に変更した。
  並び順・`deferred` 数・探索結果は同じ。
- 履歴・キャッシュのキーは u64 Zobrist と小さなタプルだけなので、SipHash から軽量ハッシャーに変更した。
  キャッシュにはパスの指紋を追加し、完全パス比較の前に不一致を高速に棄却する（完全一致比較は維持）。
- `Board::eq` はハッシュ系フィールドを先に比較して不一致を早期棄却する（全フィールドの完全比較は維持）。
- `movegen` の `attackers_stack` / `is_attacked` / `count_attackers_on` をビットボードの逆引きテーブルで実装し、
  `piece_attacks_square` は事前計算したステップ攻撃集合と `between` テーブルで判定する。
  `attackers_stack` はビットボードから昇順に取り出すため、従来のソート済み順序と一致する。
- 攻撃判定の差分回帰テスト `tests/movegen.rs` を追加した
  （ランダム盤面上の全駒・全対象平方で `piece_attacks_square` / `is_attacked` を参照実装と比較）。

### 同一予算の比較（変更前 = `29b8cc0`、変更後 = 本変更）

review 探索: `--mid --pvs-from PV --level 3`、同一ノード予算（`z130` のみ 4M、他は 2M）。
10作すべてで出力（`pvs=`、`review_rounds=`、未確定・短縮フォーク数）が完全一致した。

| 作品 | 変更前 | 変更後 | 倍率 |
|---|---:|---:|---:|
| z003 | 1.261s | 0.710s | 1.78x |
| z032 | 1.389s | 0.744s | 1.87x |
| z056 | 0.065s | 0.046s | 1.42x |
| z061 | 1.306s | 0.830s | 1.57x |
| z070 | 0.080s | 0.054s | 1.49x |
| z086 | 1.108s | 0.715s | 1.55x |
| z123 | 0.027s | 0.017s | 1.53x |
| z130 | 2.180s | 1.433s | 1.52x |
| z162 | 1.323s | 0.888s | 1.49x |
| z186 | 0.097s | 0.058s | 1.66x |

proof-first 探索: `bench/staged.py` の12秒枠（`--nodes 2000000 --workers 6`）を代表10作で比較。
9作は Complete のまま提案・PV・work が変更前と完全一致し、未解決の `z009` は同じ12秒で
work が 5,470,848 → 6,783,616（+24.0%）に増えた（提案は両方 `Unknown/Deadline`）。
`z009` の 12秒単体実行でも work 5,763,840 → 7,069,504（+22.7%）を確認した。

### 検証

`cargo fmt --check`、`cargo clippy --offline --locked --all-targets -- -D warnings`、
`cargo test --offline --locked --release`、`python3 -m unittest discover -s bench` がすべて通過。
既存の詰み・監査・review 回帰テストに加え、上記の攻撃判定差分テストを追加した。

## 追加高速化（origin/main 50b2d6b マージ後）

比較基準は `origin/main`（`50b2d6b`）。`main` は変更していない。
未コミットだった高速化を次のコミットに分割し、`origin/main` をマージした。

| コミット | 内容 |
|---|---|
| `e4ebb0e` | 王手生成: `discovered_check_blockers` / `pinned_lines` の圧縮、`visit_to!` の事前フィルタ |
| `b5835d5` | 攻撃数: `count_attackers_both` で両色を1回で計算 |
| `c6509a1` | 置換表: クラスタごとのタグ配列（16バイト/8ウェイ）。同じ MB 指定でのクラスタ数は変更しない |
| `32bed62` | `search_inner` の `is_mated` 事前チェック削除（後段の空手番分岐と同一の終局処理） |
| `8dbb44d` | `origin/main` をマージ。競合した `src/compose.rs`・`src/lib.rs`・`tests/engine.rs` は main 側を採用し、`29b8cc0` の短縮不具合の修正を取り込んだ |
| `2321327` | `sort_by_key` による王手手順の並べ替え |
| `3779af9` | 王手生成・攻撃数・置換表タグの回帰テスト追加 |

### 探索結果の一致（同一ノード数）

`origin/main` と変更後のバイナリを同じノード数で実行し、`*_ms` の値を除く全出力を比較した。
時間切れで止まった実行はない。

- proof-first（`--proof-first --proposal-only --nodes 2000000 --ms 60000`）:
  `z010, z027, z038, z045, z063, z076, z086, z087, z130, z144` の10作すべて一致。
  提案手順、`work`、置換表の hits / misses / replacements を含む。
- review（`--mid --pvs-from <作意> --level 3 --nodes 2000000`）:
  `z003, z032, z056, z061, z070, z086, z123, z130, z162, z186` の10作すべて一致。
  `pvs=`、`review_rounds=`、フォーク数を含む。

### 速度（同じ作品、変更前後を交互に各5回、中央値）

proof-first（2Mノード、60秒上限。全実行が上限前に完了）:

| 作品 | 変更前 | 変更後 | 倍率 |
|---|---:|---:|---:|
| z010 | 0.0175s | 0.0169s | 1.04x |
| z027 | 0.1568s | 0.1295s | 1.21x |
| z038 | 0.5248s | 0.4541s | 1.16x |
| z045 | 2.1885s | 1.9146s | 1.14x |
| z063 | 2.4393s | 2.2828s | 1.07x |
| z076 | 0.0093s | 0.0093s | 1.00x |
| z086 | 0.8351s | 0.8083s | 1.03x |
| z087 | 1.2218s | 0.9979s | 1.22x |
| z130 | 1.9722s | 1.5811s | 1.25x |
| z144 | 1.7826s | 1.5101s | 1.18x |

review（2Mノード）:

| 作品 | 変更前 | 変更後 | 倍率 |
|---|---:|---:|---:|
| z003 | 0.1508s | 0.1416s | 1.07x |
| z032 | 0.7669s | 0.7306s | 1.05x |
| z056 | 0.0203s | 0.0195s | 1.04x |
| z061 | 0.8387s | 0.7821s | 1.07x |
| z070 | 0.0552s | 0.0517s | 1.07x |
| z086 | 0.7238s | 0.6422s | 1.13x |
| z123 | 0.0367s | 0.0348s | 1.06x |
| z130 | 0.9302s | 0.8794s | 1.06x |
| z162 | 0.9198s | 0.8464s | 1.09x |
| z186 | 0.3446s | 0.3306s | 1.04x |

`z076` は9ms程度で起動時間の影響が大きく、変更の効果は見えなかった（1.00x）。
その他の作品では 1.03〜1.25x の短縮が見られた。個別コミットごとの寄与は分離していない。
234作の再測定はまだ行っていない。

### 検証

- vendor テスト（`bench/vendor_test.sh`）: **120 passed, 0 failed, 3 ignored, 1 filtered out**。
  追加テストは、王手生成の集合一致・重複なし・40万局面の順序ハッシュ一致、両色攻撃数の一致、
  置換表タグの同期と全走査 lookup の一致（格納・上書き・優越置換・追い出し・GC・clear）。
- ルートの受入検査: `cargo fmt --check`、`cargo clippy --offline --locked --all-targets -- -D warnings`、
  `cargo test --offline --locked --release`、`python3 -m unittest discover -s bench` がすべて通過。

## 主探索の高速化（origin/main 014661f 比）

proof-first の df-pn を、探索順と結果を変えずに約1.9倍にした。

- 盤面: 角筋・飛筋・香・歩の駒を `Board` のビットボードで持ち、利き・王手・受けの判定を升の走査から置き換えた。
- 指し手: 子局面を調べるときに計算したハッシュを `make_move` でも使う。手のバッファは使い回す。
- 置換表: 探索前にタグをキャッシュへ読み込み、格納先もタグで選ぶ。形式とクラスタ数は同じ。
- 持駒: 証明駒・反証駒を `u32` に詰めたまま比較・合成する。

### 速度

x86_64・4コア。2Mノード上限、変更前後を交互に各3回、3本並列（コア固定）、中央値。

| 局面 | work | 変更前 | 変更後 | 倍率 |
|---|---:|---:|---:|---:|
| z130 | 850,393 | 2.572s | 1.316s | 1.95x |
| z189 | 2,000,001 | 6.113s | 3.125s | 1.96x |
| z087 | 593,249 | 1.632s | 0.856s | 1.91x |
| `movegen.rs` の試験局面 | 676,929 | 2.402s | 1.329s | 1.81x |
| `shortest_tt.rs` の試験局面 1 | 2,000,001 | 7.279s | 3.592s | 2.03x |
| `shortest_tt.rs` の試験局面 2 | 2,000,001 | 6.065s | 3.068s | 1.98x |
| `shortest_tt.rs` の試験局面 3 | 1,143,805 | 2.800s | 1.576s | 1.78x |
| `tt_dfpn.rs` の試験局面 | 2,000,001 | 5.219s | 2.924s | 1.78x |

幾何平均 1.90x。同じ王手生成を使う review（`--mid --pvs-from <候補> --level 3 --nodes 300000`、6局面）は 1.17x。
aarch64 はビルドの確認だけで、速度は測っていない。234作の再測定もまだ行っていない。

LTO と `codegen-units = 1` は上乗せが約1%で、ビルド時間が約2倍になるため採用しなかった。

### 検証

リポジトリ内の158局面で、時間の値を除く全出力が変更前と一致した（手順、`work`、置換表の hits / misses / replacements を含む）。

- proof-first: 400,000ノード、`--eager` は100,000ノード
- `--proposal-only`（既定モード）: 20,000ノード
- review: 候補が出た85局面で `--mid` と `--mid3`、各60,000ノード

追加テストは、差分更新した盤面と作り直した盤面の一致、受けの手の集合と順序、利き・合駒・王手の打てる駒種、
手の並べ替え、詰めた持駒の演算を対象とする。vendor テストは 127 passed、0 failed。

## 再現用ファイル（測定作業ディレクトリ）

測定作業ディレクトリ配下（リポジトリには含めていない）:

- `results/attempts.csv`, `results/summary.json`: 統一条件の全試行（411行、234作）
- `audit300_2m.csv`, `audit300_50k.csv`: 最終監査
- `results_shorten/`, `audit_shorten_2m.csv`: 短縮実験
- `results_lm/`, `audit_lm.csv`: 60秒＋短縮の再探索
- `logs_staged300_current.out`, `logs_audit300_2m.out` など: 実行ログ
