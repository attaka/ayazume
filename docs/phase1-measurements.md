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

## 再現用ファイル（測定作業ディレクトリ）

`/Users/ataka/Documents/Codex/2026-12-27/deepseek1214` 配下:

- `results/attempts.csv`, `results/summary.json`: 統一条件の全試行（411行、234作）
- `audit300_2m.csv`, `audit300_50k.csv`: 最終監査
- `results_shorten/`, `audit_shorten_2m.csv`: 短縮実験
- `results_lm/`, `audit_lm.csv`: 60秒＋短縮の再探索
- `logs_staged300_current.out`, `logs_audit300_2m.out` など: 実行ログ
