# NORN の開発者向けの情報

取得のしかた・設定ファイル・自動起動の登録・ログなど、仕組みの詳しい説明です。使い方は [README.md](README.md) にあります。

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
