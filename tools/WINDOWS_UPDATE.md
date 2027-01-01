# 繪匣 Windows 更新與版本交付

自 26.1214.4 私版起，Windows 桌面版使用 Velopack 1.2.161。初次安裝及舊版遷移使用重新封裝的 NSIS。Linux、無頭版維持原流程。正式發版前需在公開匯出樹重新建置。未授權時不對外發布。

## 日常操作

1. 依專案原規則升版，核對 Cargo.toml、Cargo.lock、tauri.conf.json、更新說明、手冊、README 與公告測試。先跑前端、Rust 及 Clippy。
2. 準備 .NET 8 SDK、7-Zip、Tauri CLI 和 Velopack CLI。第一次初始化可執行 `dotnet tool install vpk --version 1.2.161 --tool-path <工具目錄>`。若 vpk 未加入 PATH，每條腳本命令加 `--vpk "<工具目錄>\vpk.exe"`。使用原有 Cargo target，跨樹時 CARGO_TARGET_DIR 必須是既有 target 的絕對路徑。
3. 從專案根目錄執行下列指令，Python 需能實際執行。在 Windows 上略過商店占位的 python.exe。輸出目錄必須尚未存在。先驗測再打包。

```powershell
python -I -X utf8 tools/test_windows_update.py --scratch "<隔離測試目錄>"
python -I -X utf8 tools/pack_windows.py --trial --legacy "<前版傳統 NSIS>" --output "<新試玩包目錄>"
```

### 公開來源與安裝程式分開驗收

若在開發工作樹，先使用下方指令。目的地必須是工作樹以外、尚未存在的新目錄。只建立候選來源，不會提交、發布或使用簽章金鑰。

```powershell
python -I -B -X utf8 tools/test_public_export.py
python -I -B -X utf8 tools/export_public.py "<新目錄>" --with-vendor
```

切換到匯出的目錄，執行 `python -I -B -X utf8 tools/check_distribution.py`、前端與後端測試。公開來源清單 `tools/public_inventory.json` 會核對檔名、內容及引用；上線前重新檢查。缺檔、額外資源或切分區段有變更時，回開發樹審核，不要在匯出目錄補檔、手改清單或只切換頻道。取得的原始碼若已是公開候選，直接從核對清單開始即可。

私版保留手動安裝。公開版打包必須來自已審核的公開匯出樹，並由發版環境提供 TAURI_SIGNING_PRIVATE_KEY 或 TAURI_SIGNING_PRIVATE_KEY_PATH 及 TAURI_SIGNING_PRIVATE_KEY_PASSWORD。不可輸出金鑰值。舊版用的安裝檔和新版索引分別簽章，均綁定完整版本。

```powershell
python -I -X utf8 tools/pack_windows.py --notes-file "<更新說明>" --legacy "<傳統 NSIS>" --output "<新公開包目錄>"
python -I -X utf8 tools/pack_windows.py --notes-file "<更新說明>" --previous "<上一版 PaintDeck-x.y.z-full.nupkg>" --output "<下一版公開包目錄>"
```

第一次沒有舊的 full.nupkg，略過 --previous。日常發版加 --previous，自動以同頻道前版建立差分。若差分比完整包大，就只發完整包。--legacy 可重複傳入已驗證的舊版傳統安裝檔，用來辨識可清理的舊檔。舊玩家可能跨版，建議保留最後幾版傳統 NSIS 當辨識來源。--built 僅限重用已驗證且未變動的私版中繼包。

## 發行檔與驗收

- 只交付 pack_windows.py 指定輸出目錄的成品。Tauri target 下的 NSIS 是中繼包，直接發布會繞過固定入口。工具不會自行上傳。公版全部檔案同一個 vX.Y.Z release 發布，保留檔名，最後再設為 latest。包括安裝檔與 .sig、latest.json、paintdeck-index.json 及其 .sig、完整 .nupkg、選配的差分 .nupkg 和 SHA256SUMS.txt。補 Linux 產物後更新校驗清單。保持舊版可讀的 platforms.windows-x86_64。
- 公開版 Tauri 延續查詢和使用者確認。新版先驗證 latest.json 中的 paintdeck 索引簽章與版本，再從固定官方來源下載。比對差分 SHA-256，使用 Update.exe patch，驗證解壓後的檔名與內容。跨版、基底不符或差分失敗改取完整包。完整包驗證 SHA-256。未通過驗證不會執行。私版永不自動跟隨公開版。
- 第一輪啟動用根目錄 anima-app.exe。主程式實際位於 current\anima-app.exe。Update.exe 旁有 .portable 與 .paintdeck-managed 識別。模型、作品與使用者資料必須留在 current、paintdeck-packages 之外。禁止直接用 vpk Setup.exe 安裝到已有其他資料的資料夾。
- 升級前查佇列、下載、助手和其他任務。用原本的桌面或開始功能表捷徑開新版，查 /api/system、/api/app/update 的 current_version、engine、install_dir、channel，以及 /api/state.online。應為 Velopack、正確根目錄和頻道。驗 8190 資源雜湊與 8188 可用性。完整退出後重試原有捷徑，注意系統匣常駐。測試腳本用臨時金鑰及假程式，無法取代公開簽章和舊版升級驗收。
- 快取在 paintdeck-packages。首次可按需從 seed.json 和已安裝內容重建差分基底。新版桌面服務首次回報狀態後，清除較早完整包，僅保留目前需要的基底。遷移僅清理與已知安裝包雜湊相同的檔案，保留使用者新增或修改的檔案。空的舊目錄可保留。

## 失敗復原

更新前下載失敗維持目前程式。換版中斷由 Velopack 處理檔案切換錯誤。若版本與 expected 不同，介面會提示。未提供任意啟動崩潰後自動降版。先記錄實際 exe、捷徑目標、登錄安裝位置、更新前後版本與頻道。資料或模型留在原位，原路徑用同頻道完整過渡安裝檔修復。若遇到既有的同名 current 或中斷暫存目錄，先辨識所有權，禁止整個刪除安裝根目錄或玩家資料。舊捷徑指向另一份安裝時，重新釘選正確根目錄的入口。

參考 [Velopack Windows](https://docs.velopack.io/packaging/operating-systems/windows)、[Tauri updater](https://v2.tauri.app/plugin/updater/)。
