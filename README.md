# MXC Shell

**繁體中文** · [English](README.en.md)

Windows 上的隔離文件工作區。Rust Controller 建立 MXC ProcessContainer 政策，Rust Worker 在原生 BaseContainer 中透過 stdin/stdout 收送一筆 JSON，直接讀寫宿主授權目錄。互動終端和單次 CLI 共用這條執行路徑。

## 快速開始

需要支援 MXC Process Isolation（PSEC）的 Windows 11 x64。從 GitHub Releases 下載並完整解壓 Windows x64 ZIP，保留兩個執行檔在同一個目錄。在解壓縮後的目錄執行以下指令，並輸入你選的現有本機資料夾絕對路徑，例如 `D:\Projects\Docs`。

```powershell
$workspace = Read-Host '輸入已存在的工作區絕對路徑'
.\mxcshell.exe --workspace $workspace --access ro --probe
.\mxcshell.exe open --workspace $workspace --access rw
```

[Microsoft MXC Windows 版本支援](https://github.com/microsoft/mxc/blob/main/docs/backends/process-container/os-version-support.md)

### ProcessContainer 政策範例

MXC Shell 啟動時依 `--workspace`、`--access`、`--readonly` 和實際的 Worker 路徑建立政策。工作區可以位於任何本機磁碟上，路徑須指向已存在的資料夾。[ProcessContainer JSON 範例](policies/examples/processcontainer.json)

JSON 裡的 `C:\Users\ExampleUser\...` 是示意路徑。若手動交給 MXC 工具使用，請將工作區、參考資料夾和 Worker 換成實際的絕對路徑。`process.cwd` 指向工作區，`process.commandLine` 指向同一個列於 `readonlyPaths` 的 Worker。

## 建置

在本目錄執行。需要具備 MXC Process Isolation（PSEC）的 Windows 11 x64、PowerShell 7、Rust 1.93 以上、MSVC 與 Windows SDK。建置腳本優先使用專案內的 Rust 工具鏈，再查找 PATH 上的 Cargo。鎖定 Microsoft `mxc-sdk` 1.2.0，使用 Rust V1 API。

```powershell
pwsh -NoProfile -File .\scripts\build.ps1
.\dist\mxcshell.exe --help
```

初次取得相依套件需要 crates.io。相依套件已快取時，可加 `-Offline`。部署時將 `dist` 中的兩個執行檔放在同一可信任的目錄。

## 互動工作區

沿用快速開始設定的 `$workspace` 開啟工作區。提示符顯示目前位置及 `[RW]` 或 `[RO]`。

```powershell
.\dist\mxcshell.exe open --workspace $workspace --access rw
```

```text
Docs:/ [RW]> ls
Docs:/ [RW]> cd notes
Docs:/notes [RW]> write "first draft.md" "# MXC artifact"
Docs:/notes [RW]> read "first draft.md"
Docs:/notes [RW]> cd /
Docs:/ [RW]> edit "long report.md"
Docs:/ [RW]> exit
```

`cd` 支援工作區內的相對路徑與 `..`，`cd /` 回到授權根目錄。超出根目錄的操作會遭拒，失敗的 `cd` 會停在原位置。RW 工作區的子目錄沿用寫入授權，RO 模式拒絕寫入。額外的 `--readonly` 參考目錄透過 `read-reference <索引> <路徑>` 使用。

每筆 `ls`、`read` 或 `write` 各啟動一次隔離 Worker。終端負責顯示、導覽和固定指令，`write` 接受單行文字。輸入 `help` 顯示指令，`exit` 結束工作區。

### Worker 啟動驗證

使用 `open --verify-worker` 可以在顯示提示符前，以本次工作區政策啟動 Worker 並驗證一次 IPC 往返。驗證期間只傳送並核對挑戰值。啟動、回覆或驗證失敗時，MXC Shell 會結束並回傳錯誤。

```powershell
.\dist\mxcshell.exe open --verify-worker --workspace $workspace --access ro
```

Shared Terminal 等本機啟動器可以同時傳入 `--ready-pipe` 與 `--ready-context`，在 Worker 驗證成功後接收啟動狀態。這組參數須搭配 `open --verify-worker`。更新整合版時，請將同一次建置的 `mxcshell.exe` 和 `artifact-worker.exe` 放在同一目錄。

### Microsoft Edit

`edit <路徑>` 在同一個互動終端開啟 Windows 內建的 Microsoft Edit，並以同一工作區政策啟動獨立 ProcessContainer。編輯器直接讀寫檔案，適合手動編輯長文件。以 `Ctrl+S` 儲存、`Ctrl+Q` 返回工作區。終端轉送會攔截編輯器的剪貼簿輸出。RO 工作區可開啟檔案，寫入由 RO 政策限制。需要具有主控台輸入與輸出的 Windows 終端，以及系統目錄內的 `edit.exe`。 [Microsoft Edit 使用說明](https://learn.microsoft.com/en-us/windows/edit/)

## 單次 CLI

`--workspace` 使用已存在的本機絕對目錄。可指定多個 `--readonly` 參考目錄。`read-reference` 的索引從 1 起算，順序與 `--readonly` 相同。

```powershell
.\dist\mxcshell.exe --workspace $workspace --access ro --probe
.\dist\mxcshell.exe --workspace $workspace --access ro list
.\dist\mxcshell.exe --workspace $workspace --access ro read 'sample.md'
.\dist\mxcshell.exe --workspace $workspace --access rw write 'result.md' '# MXC artifact'

$reference = Read-Host '輸入已存在的唯讀參考資料夾絕對路徑'
.\dist\mxcshell.exe --workspace $workspace --access rw --readonly $reference read-reference 1 'reference.md'
```

`write` 建立新檔案，單次可傳入 24,000 UTF-8 位元組。目標檔名須可用，父目錄須已存在。目錄清單至多 256 項。可寫工作區必須與可信任的部署目錄分開。CLI 接受本機絕對磁碟路徑與一般檔案元件，並拒絕 reparse point 及相互重疊的主要目錄與參考目錄。

### 分頁讀取大檔

`read` 與 `read-reference` 每頁最多回傳 24,000 個 UTF-8 位元組。小檔直接回傳原本的 `result.read` 字串。大檔回傳 `result.read_page`，包含 `text`、本頁的 `offset` 和下一頁的 `next_offset`，位置會對齊 UTF-8 字元。當 `next_offset` 為 `null` 時，已讀到檔尾。

```powershell
.\dist\mxcshell.exe --workspace $workspace --access ro read 'report.md'
.\dist\mxcshell.exe --workspace $workspace --access ro read --offset 24000 'report.md'
```

實際續讀位置以回覆的 `next_offset` 為準。互動終端同樣支援 `read --offset <位元組位置> <路徑>`，並提示下一頁位置。工作階段中若檔案內容有變動，請從第一頁重新讀取。

`--probe` 回報政策相容性，在 Windows 登入工作階段中的啟動結果以 Worker 實際執行為準。操作輸出含 SDK 結果、Worker 回覆與測量資料。回傳碼 0 表示成功、1 表示參數、I/O 或 SDK 錯誤、2 表示未提供指令、3 表示 probe 未選到 BaseContainer、4 表示 Worker 拒絕或執行失敗、5 表示有驗收項目未通過。

## 驗收

```powershell
.\dist\mxcshell.exe --self-test
```

每次在執行命令的目錄下建立 `.artifacts\fixtures\mxcshell-*`，保存合成資料、`acceptance.json` 和隔離 Worker 的輸出。外網測試預設使用 `1.1.1.1:443` 的空 TCP 連線，亦可傳入一個自有或可用於測試的公網 IPv4 位址。外網與 loopback 均先證明宿主可連線。執行驗收時使用具原生 PSEC 存取的非管理員 Windows 帳號。

## 授權

本專案依 [MIT License](LICENSE) 提供。軟體依現狀提供，作者不承諾維護、技術支援或適用性。Windows x64 ZIP 隨附第三方授權聲明。
