# NORN の開発者向けの情報

ソースからのビルドの方法と、取得のしかた・設定ファイル・自動起動の登録・ログなど、仕組みの詳しい説明です。使い方は [README.md](README.md) にあります。

## ソースからのビルド

Rust（edition 2024 に対応したバージョン。開発では 1.100.1 を使っています）と、MSVC のツールチェーン（Visual Studio の C++ ビルドツールと Windows SDK。exe のリソースのコンパイルに使います）が必要です。

```powershell
cargo build --release   # target\release\NORN.exe ができる
cargo test              # 自動テスト
```

自動テストは、使用量の API・Codex・Muse Code を実際には呼びません。ただし、次のものを実際に作ります。

- ポップアップメニュー・ポップアップ・設定のダイアログ（一瞬表示し、前面に出ることがあります）。テストが終わるまで、キーボードとマウスを操作しないでください
- 自動起動の登録のテスト用のレジストリのキー（`HKEY_CURRENT_USER\Software\NORN-test-<プロセス ID>-<番号>`）。テストの終わりに削除します

バーとポップアップの描画を PNG に書き出すテストもあります。通常の `cargo test` では実行しないので、出力先のフォルダを指定して実行します。

```powershell
$env:NORN_PREVIEW_DIR = "<出力先のフォルダ>"; cargo test write_preview_images -- --ignored
```

配布用の zip は `scripts\release.ps1` で作ります。テストと release のビルドを通した後、`target\dist\` に zip（`NORN-<バージョン>-x64.zip`）と、リリースのページの文面（[CHANGELOG.md](CHANGELOG.md) のそのバージョンの節と SHA-256）を作ります。テストも実行するので、終わるまでキーボードとマウスを操作しないでください。GitHub へのリリースは行わず、実行するコマンドを表示するだけです。`-Draft` を付けると、未コミットの変更・リモートのリポジトリが無いこと・公開日が「未定」であることなどを、止めずに警告だけにして作ります（試すとき用）。

```powershell
powershell -ExecutionPolicy Bypass -File scripts\release.ps1
```

### 模擬の取得での起動

表示と操作を確かめるときは、実際の問い合わせを送らない模擬の取得で起動します。

```powershell
target\debug\NORN.exe --run --mock --config-dir <設定フォルダ>
```

模擬の取得では、取得のたびに使用率が進み、緑・黄・赤と 100% を超える値を順に表示します。Muse Code は要ログインの表示になります。新しいバージョンの確認も、GitHub に問い合わせません。

| 引数 | 説明 |
|---|---|
| `--config-dir <フォルダ>` | 設定とログを置くフォルダ。二重起動の防止は設定フォルダごとなので、ふだん使っている NORN と並べて起動できる。指定しないと `%APPDATA%\NORN` を使い、ふだん使っている NORN が動いていれば起動できない |
| `--mock-interval <秒>` | 取得の間隔（5〜3600 秒）。操作の有無によらず、この間隔で取得する |
| `--mock-latest <タグ>` | 最新のリリースのタグを模擬する（例: `v9.0.0`）。新しいバージョンの案内を確かめるときに使う |
| `--mock-autostart-key <キー>` | 自動起動の登録を、`HKEY_CURRENT_USER` の下のこのキーに書く。指定しないと、模擬の取得でも実際の自動起動の登録（`Run` のキー）に書く |
| `--exit-after <秒>` | この秒数が過ぎたら終了する |
| `--taskbar main\|all\|<モニターの識別子>` | 表示するタスクバー。設定より優先し、設定は書き換えない |

`--mock` と `--mock-` で始まる引数を除けば、模擬でない常駐の起動にも使えます。ほかに次の起動のしかたがあります。どちらも結果をコンソールに書いて終了します。

- `NORN.exe --list-taskbars`: タスクバーと、そのモニターの識別子（設定ファイルの `taskbar` に書く値）を一覧する
- `NORN.exe --claude --codex --muse`（1つ以上）: 選んだサービスの使用量を1回ずつ取得する。実際に問い合わせを送る

## 取得のしかた

### Claude

- NORN は、Claude Code がログインのときに保存するファイル（`%USERPROFILE%\.claude\.credentials.json`）を読みます。ログインの期限が切れたときの更新には、PATH から `claude.exe` を起動できることも要ります（npm で入れた Claude Code で起動できるかは確かめていません）
- 使用量の API（`https://api.anthropic.com/api/oauth/usage`）を読むだけで、モデルへの要求は送りません
- 問い合わせには、Claude Code のログイン情報のファイルにあるトークンを使います。ファイルは取得のたびに読み直し、NORN が書き込むことはありません
- トークンの期限が切れているときは、問い合わせを送らず、Claude Code をウィンドウを出さずに起動して、ログインの更新を試みます。Claude Code はプロンプトを送らない形で起動し、フックと MCP のサーバーは動かしません。更新を試みるのは10分に1回までです
- 3回続けて更新できなかったら試みるのをやめ、「要ログイン」と出します。Claude Code でログインし直してログイン情報のファイルが変わると、また試みます

### Codex

Codex の本体は、PATH の `codex.exe`、npm で入れた Codex CLI、Codex のデスクトップアプリの順に探します。

取得のたびに `codex app-server --stdio` を起動して使用量を問い合わせ、終わったら閉じます。ログイン情報は Codex が扱い、NORN は読みません。

### Muse Code

PATH の通ったフォルダにある `muse.exe` を使います。

取得のたびに `muse serve` を起動して使用量を問い合わせ、終わったら閉じます。値が無いときは、Muse Code に使用量を読み直すよう1回頼みます。ログイン情報は Muse Code が扱い、NORN は読みません。

## 設定ファイル

設定は `%APPDATA%\NORN\config.toml` に保存します。書き換えるときの注意は、README の「[設定ファイル](README.md#設定ファイル)」にあります。

```toml
language = "auto"
taskbar = "main"
check_updates = true

[bars.claude]
five_hour = true
weekly = true
```

`[bars.codex]`・`[bars.muse]` も同じ形です。`language` は `"auto"`・`"ja"`・`"en"`、`taskbar` は `"main"`・`"all"`・モニターの識別子のどれかです。「Windows の起動時に起動する」は、このファイルではなくレジストリに保存します（「[自動起動の登録](#自動起動の登録)」）。

## 自動起動の登録

設定の「Windows の起動時に起動する」をオンにすると、レジストリ（Windows の設定の保存場所）の `HKEY_CURRENT_USER\Software\Microsoft\Windows\CurrentVersion\Run` に、値 `NORN`（`NORN.exe` の場所）を書きます。オフにすると、この値を消します。

## ログ

`%APPDATA%\NORN\norn.log` に、動きの記録（取得の状態の変化、バーを置いた場所、設定の警告、エラー）を、日付と時刻つきで書きます。トークンは書きません。1 MB を超えたら `norn.log.old` に名前を変え、新しく書き始めます（古いものは1つだけ残します）。

## 新しいバージョンの確認

つなげなかったときと、サーバーがエラーを返したときは、1時間後に確かめ直します。確かめる時期と案内のしかたは、README の「[新しいバージョンの確認](README.md#新しいバージョンの確認)」にあります。
