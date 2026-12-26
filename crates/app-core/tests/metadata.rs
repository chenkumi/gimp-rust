//! Image > Metadata:寫入後可讀回,且能復原。
use app_core::Session;
use gimp_engine::{Command, Engine};

#[test]
fn edited_fields_are_listed_and_can_be_undone() {
    let s = Session::new(8, 8);
    assert!(s.metadata().0.is_empty());
    s.run_command("Edit Metadata", |doc| Command::SetMetadata { doc, values: vec!["Title".into(), String::new(), String::new(), String::new(), "me".into()] });
    s.host().executor().flush();
    s.pump();
    let (entries, fields) = s.metadata();
    assert_eq!(entries.len(), 2);
    assert_eq!(fields[0], "Title");
    assert_eq!(fields[4], "me");
    s.engine().undo(s.doc_id()).unwrap();
    assert!(s.metadata().0.is_empty());
}
