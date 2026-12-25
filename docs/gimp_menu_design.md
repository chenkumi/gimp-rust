# GIMP 視窗選單（Windows）

依本機 `D:\GitHub\gimp-master` 的 GIMP 3.3.1 開發版原始碼整理。以下按選單順序排列，橫線表示分隔線，〔〕表示依使用狀態產生的項目。

```text
視窗（Windows）
├─ 最近關閉的面板（Recently Closed Docks）
│  └─ 〔最近關閉的面板名稱，逐項列出〕
├─ 浮動面板（Dockable Dialogs）
│  ├─ 工具選項（Tool Options）
│  ├─ 裝置狀態（Device Status）
│  ├─ ────────────────
│  ├─ 圖層（Layers）
│  ├─ 色版（Channels）
│  ├─ 路徑（Paths）
│  ├─ 顏色映射表（Colormap）
│  ├─ 色階分佈圖（Histogram）
│  ├─ 選取範圍編輯器（Selection Editor）
│  ├─ 導覽（Navigation）
│  ├─ 復原步驟紀錄（Undo History）
│  ├─ 指標（Pointer）
│  ├─ 取樣點（Sample Points）
│  ├─ 對稱繪圖（Symmetry Painting）
│  ├─ ────────────────
│  ├─ 顏色（Colors）
│  ├─ 筆刷（Brushes）
│  ├─ 繪圖動態（Paint Dynamics）
│  ├─ MyPaint 筆刷（MyPaint Brushes）
│  ├─ 圖樣（Patterns）
│  ├─ 漸層（Gradients）
│  ├─ 調色盤（Palettes）
│  ├─ 字型（Fonts）
│  ├─ 工具預設集（Tool Presets）
│  ├─ 緩衝區（Buffers）
│  ├─ ────────────────
│  ├─ 影像（Images）
│  ├─ 文件紀錄（Document History）
│  ├─ 範本（Templates）
│  ├─ 錯誤訊息主控台（Error Console）
│  └─ 儀表板（Dashboard）
├─ 工具箱（Toolbox）／新增工具箱（New Toolbox）
├─ ────────────────
├─ 〔已開啟的影像視窗，逐項列出〕
├─ ────────────────
├─ 〔已開啟的獨立面板視窗，逐項列出〕
├─ ────────────────
├─ 隱藏各面板（Hide Docks）
├─ 顯示分頁（Show Tabs）
├─ 分頁位置（Tabs Position）
│  ├─ 頂端（Top）
│  ├─ 底部（Bottom）
│  ├─ 左邊（Left）
│  └─ 右邊（Right）
└─ 單視窗模式（Single-Window Mode）
```

- 工具箱已存在時顯示「工具箱」，否則同一位置顯示「新增工具箱」。
- 「顯示分頁」與「分頁位置」僅在單視窗模式下可用。分頁位置為四選一。
- 影像與獨立面板視窗直接列在「視窗」選單中。「浮動面板」下的「影像」則是開啟影像對話方塊的固定指令。

## 原始碼依據

- 選單結構與順序取自 `menus/image-menu.ui.in.in`、`menus/dialogs-menuitems.ui.in`。
- 動態清單與選項狀態取自 `app/menus/windows-menu.c`、`app/actions/windows-actions.c`、`app/actions/dialogs-actions.c`。
- 繁體中文名稱取自 `po/zh_TW.po`，省略選單助記鍵。
