# 綾詰 Phase 1 の引き継ぎ

OpenCodeでDeepSeek 1214を選択し、専用ブランチでこの手順を実行する。探索と測定の状態をローカルの `STATE.md` に記録し、再開時に参照する。

## z130 の再現

Rust 1.87以上を使い、リポジトリのルートで実行する。次の33手は綾詰が生成した代表候補。作意は評価時の照合に使う。

```sh
cargo build --release --locked --offline
sfen='9/+R3s4/3+p1P3/1S2nNS2/1p2p1g2/+B3kp1s1/n1PP4G/3+RPG3/9 b 10p4lngb 1'
pv='6h5g 5f6e 6g6f 6e6d 9f9g L*8f 9g8f 8e8f 8d7e 6d5c 9b5b 5c4d S*4e 3e4e 3d4e 4d4e N*3g 2f3g G*3e 4e3e 5g3g 3e4d S*3e 4d3c 3e3d 3c2d L*2e 2d1d 5b1b P*1c 1b2c 1d1e 2c2d'
target/release/ayazume "$sfen" --mid --pvs-from "$pv" --level 3 --nodes 4000000 > z130-baseline.txt
grep -E '^pvs=|^unresolved-fork' z130-baseline.txt
```

前回の基準計測では26本を列挙し、6手目の桂合 `N*8f` は `stage=Shorten total_limit=19` で予算切れ。19は初手から数えた検査上限。桂合が短く詰むかの判定を計測し、同じ予算で改善前後を比較する。

## 合格条件

- 玉方の全応手を覆う証明を使い、攻方最短・玉方最長を検査する。作意は探索終了後の照合に使う。
- 代表と同手数で駒余りのない玉方変同を全件列挙する。短縮可能性が未確定の応手は保留し、代表更新後は新しい手順で列挙する。
- 小局面の反例と z130 で確認する。完了済みの検査結果を再利用する際は局面、履歴、規則、手数を照合する。
- RustとPythonのテストを通し、変更と測定条件を記録する。

```sh
cargo fmt --check
cargo clippy --offline --locked --all-targets -- -D warnings
cargo test --offline --locked --release
python3 -m unittest discover -s bench
```

## 残りの測定

同手数の未確定7作と z007 の攻方分岐を確認する。手数差65作と候補なし128作は手数差の原因調査と60秒・300秒枠の再探索を行う。最後に234作を統一条件で測定し、代表150作以上を目標とする。

全件の測定では、手元の棋譜からIDと `[SFEN, 作意のUSI指し手配列]` の対応を記述したJSONを用意する。`bench/staged.py` と `bench/audit_pvs.py` の使い方はREADMEを参照する。

## z130 の桂合だけを再検査する

初手から6手目の桂合までを固定し、33手の候補より短い総31手以内の詰みを調べる。400万ノードで総19手に絞った試行と、1600万ノードで総31手までを調べた試行は、いずれも予算切れだった。結果は未確定として扱う。

```sh
prefix='6h5g 5f6e 6g6f 6e6d 9f9g N*8f'
target/release/ayazume "$sfen" --mid --cache --after "$prefix" --max 19 --nodes 4000000
target/release/ayazume "$sfen" --mid --cache --after "$prefix" --max 31 --nodes 16000000
```

旧 `deepseek` の `9da9281` は、成・不成で初手が異なる手順を探索予算ゼロでもPVsに追加できた。現在はRustの回帰テストとPythonの照合ツールでこの混入を検出する。

## 400万ノードでの引き継ぎ後の比較

冒頭の33手を固定した MidV1、レベル3の測定。総手数は未完の短縮検査の上限を表す。

| 実装 | 消費ノード | 短縮を確認した応手 | 未解決応手 | 桂合の検査上限 |
|---|---:|---:|---:|---:|
| dc7ec8f | 4,000,000 | 36 | 4 | 19手 |
| 09670de | 3,463,640 | 39 | 1 | 21手 |
| 最終ラウンドの残予算を再配分 | 4,000,000 | 39 | 1 | 23手 |

3条件とも26本を列挙。最終ラウンドで後続の応手の検査が早く終わると、先に割当分を使い切った応手へ残予算を配る。桂合は引き続き保留。
