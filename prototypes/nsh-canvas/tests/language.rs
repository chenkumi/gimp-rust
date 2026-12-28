//! 偏好設定選正體中文時,選單與對話框以中文顯示;沒有翻譯的字串維持英文。

use nsh_core::{Size, prelude::*};
use nsh_engine::EngineConfig;
use nsh_testing::Headless;

#[test]
fn menus_and_dialogs_show_in_traditional_chinese() {
    app_core::prefs::set("language", Some("zh-TW"));
    let config = EngineConfig { viewport: Size::new(px(1280.0), px(800.0)), ..EngineConfig::new(nsh_testing::windowed_root::<nsh_canvas::App>()) };
    let mut app = Headless::start(config).unwrap();
    app.first_render().unwrap();
    app.wait_for("檔案").unwrap();
    app.press("檔案").unwrap();
    app.press("新增…").unwrap();
    app.wait_for("建立新影像").unwrap();
    // 指令搜尋:用畫面上的中文名稱找得到,結果也是中文。
    app.press("建立").unwrap();
    app.wait_for("背景").unwrap();
    app.press("說明").unwrap();
    app.press("搜尋並執行命令…").unwrap();
    app.type_text("id:Command", "向下合併").unwrap();
    app.wait_for("圖層 \u{203a} 向下合併").unwrap();
}
