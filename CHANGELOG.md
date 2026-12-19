# 変更履歴

バージョンごとの変更点です。新しいバージョンが上です。バージョンの見出しは `## v<バージョン>（公開日）` の形で書き、公開日が決まるまでは「未定」にしておきます（リリース用のスクリプト `scripts/release.ps1` はこの見出しの節をリリースの文面に使い、「未定」のままなら止まります）。

## v1.0.0（2026-12-19）

最初に公開したバージョンです。

- Claude（Claude Code）・Codex・Muse Code の使用量（5時間枠と週間枠）を、Windows のタスクバーの中にバーで表示します
- バーの色は使用率に応じて緑・黄・赤に変わります。左クリックのポップアップで、リセットの日時と残り時間を確かめられます
- タスクバーの向き（横置き・縦置き）と明暗、複数のモニター、画面の表示倍率に合わせて表示します
- 使用量を読むだけで、モデルへの要求は送りません
- 画面の文字は日本語と英語です。新しいバージョンがあれば、ポップアップと右クリックのメニューに表示します

The first public version.

- Shows the usage (5-hour and weekly limits) of Claude (Claude Code), Codex, and Muse Code as bars inside the Windows taskbar
- The bar color changes to green, yellow, or red with the usage. The popup shown by left-clicking the bars shows the reset date and time and the time left
- Follows the taskbar position (horizontal or vertical), the light or dark mode, multiple monitors, and the display scaling
- Only reads the usage, and sends no requests to the models
- The display language is English or Japanese. If a new version is available, it is shown in the popup and in the right-click menu
