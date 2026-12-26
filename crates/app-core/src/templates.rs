//! File > Create Template(`file_new_template_callback`):使用者自己的影像範本,出現在 New Image 的範本清單。
//! 記下影像的尺寸、解析度、單位與像素型態;前端用 `set_templates_file` 指定存放位置,沒指定時只留在記憶體。

use std::path::PathBuf;
use std::sync::Mutex;

use gimp_engine::Unit;

#[derive(Clone, Debug, PartialEq)]
pub struct UserTemplate {
    pub name: String,
    pub width: u32,
    pub height: u32,
    pub xres: f64,
    pub yres: f64,
    pub unit: Unit,
    pub gray: bool,
    /// 0..=3:8 / 16 位元整數、16 / 32 位元浮點。
    pub depth: u8,
    pub linear: bool,
}

struct Templates {
    store: Option<PathBuf>,
    list: Vec<UserTemplate>,
}

static TEMPLATES: Mutex<Templates> = Mutex::new(Templates { store: None, list: Vec::new() });

pub fn set_templates_file(store: PathBuf) {
    let mut t = TEMPLATES.lock().unwrap();
    t.list = std::fs::read_to_string(&store).map(|s| s.lines().filter_map(parse).collect()).unwrap_or_default();
    t.store = Some(store);
}

pub fn list() -> Vec<UserTemplate> {
    TEMPLATES.lock().unwrap().list.clone()
}

/// 重名時加上 ` #1`、` #2`…;回傳實際用的名稱。
pub fn add(mut template: UserTemplate) -> String {
    let mut t = TEMPLATES.lock().unwrap();
    let base = template.name.replace(['\t', '\n', '\r'], " ").trim().to_owned();
    let base = if base.is_empty() { "(Unnamed)".to_owned() } else { base };
    template.name = base.clone();
    let mut n = 0;
    while t.list.iter().any(|o| o.name == template.name) {
        n += 1;
        template.name = format!("{base} #{n}");
    }
    let name = template.name.clone();
    t.list.push(template);
    write(&t);
    name
}

/// Templates 對話框的複製(`templates-duplicate`):同樣的內容,名稱加上編號。
pub fn duplicate(name: &str) -> Option<String> {
    let template = list().into_iter().find(|t| t.name == name)?;
    Some(add(template))
}

/// Templates 對話框的編輯:原地換掉 `old`;新名稱和別的範本重名時加編號。
pub fn replace(old: &str, mut template: UserTemplate) {
    let mut t = TEMPLATES.lock().unwrap();
    let Some(at) = t.list.iter().position(|o| o.name == old) else { return };
    let base = template.name.replace(['\t', '\n', '\r'], " ").trim().to_owned();
    let base = if base.is_empty() { old.to_owned() } else { base };
    template.name = base.clone();
    let mut n = 0;
    while t.list.iter().enumerate().any(|(i, o)| i != at && o.name == template.name) {
        n += 1;
        template.name = format!("{base} #{n}");
    }
    t.list[at] = template;
    write(&t);
}

/// Templates 對話框的刪除。
pub fn remove(name: &str) {
    let mut t = TEMPLATES.lock().unwrap();
    t.list.retain(|o| o.name != name);
    write(&t);
}

fn line(t: &UserTemplate) -> String {
    format!("{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\n", t.name, t.width, t.height, t.xres, t.yres, t.unit.abbreviation(), t.gray, t.depth, t.linear)
}

fn parse(line: &str) -> Option<UserTemplate> {
    let mut f = line.split('\t');
    Some(UserTemplate {
        name: f.next()?.to_owned(),
        width: f.next()?.parse().ok()?,
        height: f.next()?.parse().ok()?,
        xres: f.next()?.parse().ok()?,
        yres: f.next()?.parse().ok()?,
        unit: {
            let abbreviation = f.next()?;
            Unit::ALL.into_iter().find(|u| u.abbreviation() == abbreviation)?
        },
        gray: f.next()?.parse().ok()?,
        depth: f.next()?.parse().ok()?,
        linear: f.next()?.parse().ok()?,
    })
}

fn write(t: &Templates) {
    let Some(store) = &t.store else { return };
    if let Some(dir) = store.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = std::fs::write(store, t.list.iter().map(line).collect::<String>());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_template_survives_the_file_and_names_stay_unique() {
        let a = UserTemplate { name: "Card".into(), width: 1050, height: 600, xres: 300.0, yres: 300.0, unit: Unit::Inch, gray: true, depth: 1, linear: false };
        assert_eq!(parse(line(&a).trim_end()), Some(a.clone()));
        assert_eq!((add(a.clone()), add(a)), ("Card".into(), "Card #1".into()));
        remove("Card");
        assert_eq!(list().iter().map(|t| t.name.as_str()).collect::<Vec<_>>(), ["Card #1"]);
    }
}
