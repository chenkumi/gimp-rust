選單列(File/Edit/Select/…)

\- 高度是 40 px,由 MENU_H 定義(prototypes/nsh-canvas/src/theme.rs:17)。每個標題左右各留 12 px 內距(lib.rs:1918)。

\- 字體大小是 14 px。專案沒有設定任何字級,選單文字用的是 NSH 的預設值 px(14.0)(nsh-core/src/text.rs:200)。我只查了預設值的來源,沒有確認 NSH 的 root 有沒有在別處覆寫。

\- 字型沒有指定,用 NSH 的預設字型。

NSH 字體渲染參數

Windows 端用 DirectWrite,渲染參數在 nsh-platform-windows/src/text.rs:3453 的 rendering_params。

\- gamma: 取系統 ClearType 調校值和下限 2.0 兩者較大的。下限是寫死的常數 MIN_TEXT_GAMMA,用來對齊 Chrome 的字重。

\- 對比增強: 同樣取系統值和下限 1.0 的較大者(MIN_TEXT_CONTRAST)。灰階用的對比也是這個規則。

\- 抗鋸齒: 固定為灰階,ClearType level 為 0,像素幾何為 FLAT,不會有子像素色邊。

\- 縮放比例大於 1.01(125% 以上): 用 NATURAL_SYMMETRIC。100%: 用 DEFAULT,跟隨字型的 gasp 表。

\- 系統關閉「平滑螢幕字型邊緣」: 用 ALIASED。

所以應用程式沒有可以調的介面。這些值要嘛來自 Windows 的 ClearType 調校器,要嘛是 NSH 內部常數,nsh-canvas 沒辦法在執行時改。

\- 想變粗或變細: 可以在 Windows 的 ClearType 調校器(cttune)裡把 gamma 或對比調到比下限更高。這樣能加粗,但不能比 2.0 或 1.0 更低。

\- 要完全自訂: 只能修改 D:\\GitHub\\nsh-main 裡的那兩個常數,或在那裡加一個設定入口。這是改 NSH 本身,不是改本專案。

要我評估在 NSH 加一個可由應用程式覆寫 gamma 和對比的入口嗎?