# 跨功能健檢
在專案根目錄執行 node tools/health.mjs。需要 Node 22.13 以上、Chrome 或 Edge、Python、Rust、已快取的 Cargo 相依套件及 vendor 檔案。保持 8193 空閒。
加 --live 使用已建置的 debug 伺服器；Windows 可設定 PAINTDECK_HOME 指向已安裝的 current 目錄並加 --installed。加 --wide 測兩種寬度。
測試使用隔離圖庫與模擬推論服務，不進行真實推論。輸出在 work/health/時間戳/，失敗時退出碼非零。