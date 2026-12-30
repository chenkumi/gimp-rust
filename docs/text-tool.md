# 文字工具:畫布上的文字框

對照 GIMP 的 `gimptexttool.c`、`gimptexttool-editor.c`、`gimptoolrectangle.c`。實作在 `crates/app-core/src/tool/builtin/text_tool.rs`
(工具狀態機)、`crates/app-core/src/text_edit.rs`(插入點與選取)、`prototypes/nsh-canvas/src/input.rs`(畫面與輸入)。

## 已對齊 GIMP 的行為

| 行為 | GIMP | 這裡 |
|---|---|---|
| 點空白處 | 只留一個待建的空框(`connect(NULL)` + `editor_start`),打第一個字才建圖層 | 同。待建框是工具的覆蓋層(插入點與框線),Esc、右鍵、點框外會取消或移動它 |
| 拖出矩形 | 固定框(`box-mode fixed`) | 同。拖曳中即時顯示框的範圍 |
| 點到另一個文字圖層 | 選取它(`gimp_image_pick_text_layer`) | 同 |
| 8 個控制點 + 中央 | `GimpToolRectangle`;縮放標籤 Reshape Text Layer、移動 Move Text Layer | 同。控制點是框外的方塊;邊短於 3 個控制點時省略該邊中點,兩邊都短於 4 個時省略中央;Alt+拖曳框內也是移動 |
| 拖曳控制點 | 框跟著指標 | 同。一個交易(預覽即時重排),放開才提交,一個復原步驟 |
| 雙擊選字、三連擊選行 | `gimp_text_tool_editor_button_press` | 同。斷字是簡化版(同一類字元的連續一段,中日韓文字整段算一個字,不查字典) |
| Ctrl+B / I / U | 樣式 | 同,套用到選取範圍;沒有選取時套用到接著輸入的字 |
| Ctrl+Z / Y | 文字緩衝的復原 | 復原整份文件的歷史(文字編輯合併成一步) |
| Up / Down | 依排版移到上下一行、水平位置不變 | 同(用引擎的排版,不是輸入框自己的) |
| 輸入法 | `GtkIMContext`,組字文字插進緩衝區並加底線 | 見下 |

## 與 GIMP 不同、或尚未對齊

- **輸入法組字文字**:GIMP 把組字中的文字插進文字內加底線,每次變動重新插入。這裡圖層的文字要等組字送出才改變,組字文字是浮在插入點上的底線文字(字級跟著文字大小與縮放)。輸入法候選視窗跟著透明輸入框的插入點;輸入框用 `on_caret_move` 回報的位置平移,讓它自己的插入點落在引擎的插入點上(輸入框用自己的字型與換行,平移後才對齊)。
- **鍵盤輸入**:畫布上疊一個透明的原生輸入框(`text_field`),輸入法、複製、剪下、貼上、全選都由它處理(NSH 只有原生輸入框支援輸入法)。Ctrl+Z / Y / B / I / U 與 Up / Down 用 `on_key_with_handle`(`When::Always`)搶在輸入框之前處理,輸入框沒有焦點時放行。
- **備援字型**:主字型缺字時先試固定清單(微軟正黑體、微軟雅黑、Yu Gothic、Noto Sans CJK 等),清單也沒有的字再搜尋所有系統字型(每字元只搜一次)。一次排版最多多載入兩個備援字型,不是逐字各用各的字型;GIMP 靠 Pango / fontconfig,規則不同。
- **內距**:`TextParams::padding`(工具選項 Padding)是本專案自己的擴充,GIMP 沒有。XCF 的 `gimp-text-layer` 沒有這個欄位,所以另存成圖層 parasite `gimp-rust-text-padding`(內距為 0 時不寫);本專案存的檔再開會還原,GIMP 開啟時當一般 parasite 保留,但文字框沒有內距。
- **控制點游標**:四角斜向箭頭、上下邊上下箭頭、左右邊左右箭頭、中央手形;待建框沒有控制點。
- **快速樣式列**:畫布上文字框上方的浮動列(Bold、Italic、Underline、Strike、Bigger、Smaller、字型、字級、左 / 中 / 右對齊)。字型、字級與對齊作用在整個圖層(文字工具的選項);GIMP 3 畫布上那一列的字型與字級可只套用選取的字,顏色、基線、字距在工具面板。
- **清空文字**:引擎不接受空白文字,所以刪光文字的當下就移除圖層(GIMP 是離開工具時才移除,`remove_empty_text_layer`),原來的框(動態框的左上角或固定框的矩形)留成待建框,接著打字會在同一處建新圖層;Undo 是兩步(移除圖層、先前的文字編輯)。
- **Text to Path**(Layer 選單,`Command::TextToPath`):字形輪廓成一條新路徑(名稱是圖層名稱,設為目前路徑),曲線保留字型的貝茲曲線(二次升成三次),底線與刪除線是矩形;排版與圖層相同。
- **Text along Path**(Layer 選單,同一個 `Command::TextToPath` 帶 `along`):輪廓依目前路徑彎曲,演算法照 `gimppath-warp.c`(x 當弧長、y 當法線位移,垂直中心落在路徑上,超過末端沿切線延伸,多條筆劃依序接續);只有水平排版,沒有直排的旋轉分支(引擎沒有直排)。弧長與取點是對攤平的折線做的,GIMP 用容差 0.2 的內插,結果可能差在小數位;弧長不到 2 的起點夾在起點。沒有目前路徑或文字圖層時選單不動作。
