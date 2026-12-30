# DeepSeek ハーネス

課題と合格条件はClaude（または人）が書き、DeepSeekがリポジトリのコピー上で実装し、手元の `harness.py` が判定する。DeepSeekはOpenCodeからRouterPlus Pass経由で動かす。

## 使い方

```sh
harness/setup.sh                                  # OpenCodeを入れる。新しいVMでは最初に1回
python3 harness/harness.py run <課題>            # DeepSeekに作業させて判定する
git apply <結果の patch>                          # 差分を読んでから取り込む
```

- APIキーは環境変数 `TM_API_KEY` で渡す。クラウド環境で `api.routerplus.com` のシークレットを保存済みなら不要。
- `-n 3` で3候補を並列に作る。Passの同時要求は5件までなので、上限は3。
- 思考量は `task.json` の `"effort"` で `high`（既定）か `max` を選ぶ。`--effort max` で1回だけ変えられる。テスト作成や集計は `high`、探索の改善や難しい短縮検査は `max` を目安にする。
- 1回の制限時間は `high` が600秒、`max` が1800秒。`--timeout` で変えられる。不合格なら判定結果を渡して1度だけやり直させる（`--attempts`）。それでも不合格ならClaudeが引き取る。
- コピーと結果は一時領域（`--out` で変更）に残る。`result.json` に判定、所要時間、トークン数、定価換算の費用、パッチとログの場所を書く。Claudeは結果と差分だけを読めばよい。

## 課題の書き方

`harness/tasks/<名前>/` に `task.md`（英語の指示）と `task.json` を置く。`promotion-square` は実施済みの例で、`--base ad92e67` を付けると再実行できる。

| kind | 合格条件 | `task.json` の項目 |
|---|---|---|
| `mutant` | 新しいテストが、元のコードで成功し `mutant.patch` を当てたコードで失敗する | `tests`: 実行するテスト名 |
| `same-output` | テスト内の全局面で、時間以外の出力が変わらない | 任意: `cases`、`min_speedup` と `bench`（計測する引数） |
| `search` | 同じノード予算で未解決の応手が減り、悪化した局面がなく、列挙完了済みの結果も変わらない | `cases`: `--nodes` を含む引数の配列 |
| `plain` | 共通条件だけ | |

共通条件: 変更は `allow` で始まるパスだけ。既存テストの変更・削除・無効化は不可（テストの改修が課題なら `"edit_tests": true`）。CIの全コマンドを通過。

`same-output` は、基準側で2秒を超える局面を比較から外して件数を表示する。詰み発見後の処理が実時間で打ち切られ、出力が実行ごとに変わりうるため。

## 判定できないこと

- テストの期待値が将棋として正しいか。プログラムの出力を写しただけでも `mutant` は合格する。差分を読んで確かめる。
- 無駄合の規則や変同の解釈の変更は、`tests/oracle.rs` の範囲でしか検査できない。Claudeが担当する。
- レビューだけの依頼。DeepSeekの指摘は、失敗するテストで再現できたものだけ採用する。

## 隔離

DeepSeekとテストの実行にはGitHubなどのトークンを渡さず、使えるコマンドも `opencode.json` で絞る。ただし `cargo test` は任意のコードを実行できるので、サンドボックスではない。最終判定は、手元の `harness.py` と新しく書き出した基準で行う。
