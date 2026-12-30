//! 資源:漸層、調色盤、圖樣、字型(GIMP 的 Gradients / Palettes / Patterns / Fonts 對話框背後的資料)。
//!
//! 漸層與調色盤是 GIMP 隨附的檔案(`data/gradients`、`data/palettes`,GPL-3.0-or-later),編進程式裡。
//! 調色盤載入移植自 `app/core/gimppalette-load.c` 的 `gimp_palette_load`(.gpl)。
//!
//! 使用者調色盤存成 `.gpl`(`app/core/gimppalette-save.c` `gimp_palette_save`),可新增、改名、刪除,顏色可新增、刪除、換色;內建的唯讀(同 GIMP 的系統資料)。
//!
//! 未對齊:GIMP 隨附的圖樣在另一個資料庫、這裡沒有,所以內建圖樣是程式產生的幾張基本圖;使用者資料夾只讀調色盤;
//! 沒有顏色名稱與欄數的編輯,漸層不能編輯(Gradient Editor 沒做)。

use std::path::PathBuf;
use std::sync::{Arc, RwLock};

use gimp_engine::{Gradient, Pattern, Rgba};

use crate::builtin_data;

#[derive(Clone, Debug, PartialEq)]
pub struct PaletteColor {
    pub rgb: [u8; 3],
    pub name: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Palette {
    pub name: String,
    /// 面板每列幾格;0 = 由面板決定。
    pub columns: u32,
    pub colors: Vec<PaletteColor>,
}

impl Palette {
    /// `gimp_palette_load`:第一行 `GIMP Palette`,可有 `Name:` 與 `Columns:`,其後每行 `R G B 名稱`,`#` 開頭與空行略過。
    pub fn parse_gpl(text: &str, file_name: &str) -> Result<Self, String> {
        let mut lines = text.lines().peekable();
        if !lines.next().is_some_and(|l| l.starts_with("GIMP Palette")) {
            return Err("Missing magic header.".into());
        }
        let mut name = file_name.to_owned();
        let mut columns = 0;
        if let Some(n) = lines.peek().and_then(|l| l.strip_prefix("Name: ")) {
            name = n.trim().to_owned();
            lines.next();
            if let Some(c) = lines.peek().and_then(|l| l.strip_prefix("Columns: ")) {
                let c: i32 = c.trim().parse().map_err(|_| "Invalid column count.".to_owned())?;
                columns = if (0..=256).contains(&c) { c as u32 } else { 0 };
                lines.next();
            }
        }
        let mut colors = Vec::new();
        for line in lines {
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let mut rest = line;
            let mut rgb = [0u8; 3];
            for c in &mut rgb {
                // strtok(" \t") + atoi:缺少的分量是 0,超出範圍夾到 0..255。
                rest = rest.trim_start_matches([' ', '\t']);
                let end = rest.find([' ', '\t']).unwrap_or(rest.len());
                *c = atoi(&rest[..end]).clamp(0, 255) as u8;
                rest = &rest[end..];
            }
            let name = rest.trim();
            colors.push(PaletteColor { rgb, name: if name.is_empty() { "Untitled".into() } else { name.into() } });
        }
        Ok(Self { name, columns, colors })
    }

    /// `gimp_palette_save`。
    pub fn to_gpl(&self) -> String {
        let mut out = format!("GIMP Palette\nName: {}\nColumns: {}\n#\n", self.name, self.columns.min(256));
        for c in &self.colors {
            let [r, g, b] = c.rgb;
            out += &format!("{r:3} {g:3} {b:3}\t{}\n", c.name);
        }
        out
    }
}

/// 使用者調色盤:整個程式共用一份;沒有設定資料夾時只留在記憶體。
#[derive(Default)]
struct UserPalettes {
    dir: Option<PathBuf>,
    list: Vec<Arc<Palette>>,
}

static USER: RwLock<UserPalettes> = RwLock::new(UserPalettes { dir: None, list: Vec::new() });

impl UserPalettes {
    fn save(&self, p: &Palette) -> Result<(), String> {
        let Some(dir) = &self.dir else { return Ok(()) };
        std::fs::create_dir_all(dir)
            .and_then(|_| std::fs::write(dir.join(format!("{}.gpl", p.name)), p.to_gpl()))
            .map_err(|e| format!("Cannot save the palette: {e}"))
    }
}

/// 設定使用者調色盤的資料夾並讀入其中的 `.gpl`。
pub fn set_user_palette_dir(dir: PathBuf) {
    let mut list: Vec<Arc<Palette>> = std::fs::read_dir(&dir)
        .into_iter()
        .flatten()
        .filter_map(|entry| {
            let path = entry.ok()?.path();
            if path.extension()?.to_str()? != "gpl" {
                return None;
            }
            let stem = path.file_stem()?.to_str()?.to_owned();
            let text = std::fs::read_to_string(&path).ok()?;
            // 名稱以檔名為準,存回同一個檔案。
            Palette::parse_gpl(&text, &stem).ok().map(|p| Arc::new(Palette { name: stem, ..p }))
        })
        .collect();
    list.sort_by(|a, b| a.name.cmp(&b.name));
    *USER.write().unwrap() = UserPalettes { dir: Some(dir), list };
}

/// 使用者的(在前)與內建的調色盤。
pub fn palettes() -> Vec<Arc<Palette>> {
    USER.read().unwrap().list.iter().chain(EXTRA_PALETTES.read().unwrap().iter()).chain(&all().palettes).cloned().collect()
}

pub fn palette(name: &str) -> Option<Arc<Palette>> {
    palettes().into_iter().find(|p| p.name == name)
}

/// 新的空白使用者調色盤,名稱是沒有用過的 "Untitled"(`gimp_data_factory_data_new`)。
pub fn new_palette() -> Result<String, String> {
    let taken: Vec<String> = palettes().iter().map(|p| p.name.clone()).collect();
    let name = std::iter::once("Untitled".to_owned())
        .chain((2..).map(|i| format!("Untitled {i}")))
        .find(|n| !taken.contains(n))
        .expect("endless");
    let palette = Palette { name: name.clone(), columns: 0, colors: Vec::new() };
    let mut user = USER.write().unwrap();
    user.save(&palette)?;
    user.list.push(Arc::new(palette));
    Ok(name)
}

/// 改使用者調色盤的內容並存檔;內建的不能改。
fn edit_palette(name: &str, edit: impl FnOnce(&mut Palette) -> Result<(), String>) -> Result<(), String> {
    let mut user = USER.write().unwrap();
    let Some(i) = user.list.iter().position(|p| p.name == name) else {
        return Err("This palette is read-only; create a new palette first".into());
    };
    let mut palette = (*user.list[i]).clone();
    edit(&mut palette)?;
    user.save(&palette)?;
    user.list[i] = Arc::new(palette);
    Ok(())
}

/// 刪掉第 `index` 個顏色(`gimp_palette_delete_entry`)。
pub fn remove_palette_color(name: &str, index: usize) -> Result<(), String> {
    edit_palette(name, |p| {
        if index >= p.colors.len() {
            return Err("No colour is selected".into());
        }
        p.colors.remove(index);
        Ok(())
    })
}

/// 換掉第 `index` 個顏色(`gimp_palette_set_entry_color`)。
pub fn set_palette_color(name: &str, index: usize, rgb: [u8; 3]) -> Result<(), String> {
    edit_palette(name, |p| {
        p.colors.get_mut(index).ok_or("No colour is selected")?.rgb = rgb;
        Ok(())
    })
}

/// 改名(檔案跟著改)。名稱不能是空的、不能和別的調色盤重複、不能含檔名不允許的字元。
pub fn rename_palette(name: &str, new: &str) -> Result<(), String> {
    let new = new.trim();
    if new == name {
        return Ok(());
    }
    if new.is_empty() || new.starts_with('.') || new.chars().any(|c| c.is_control() || "\\/:*?\"<>|".contains(c)) {
        return Err("This is not a valid palette name".into());
    }
    // 檔名不分大小寫(Windows)。
    if palettes().iter().any(|p| p.name != name && p.name.eq_ignore_ascii_case(new)) {
        return Err("A palette with this name already exists".into());
    }
    let mut user = USER.write().unwrap();
    let Some(i) = user.list.iter().position(|p| p.name == name) else {
        return Err("This palette is read-only".into());
    };
    let mut palette = (*user.list[i]).clone();
    palette.name = new.to_owned();
    if let Some(dir) = &user.dir {
        // 先搬檔案(只改大小寫時不能「寫新的再刪舊的」),再寫入新名稱。
        std::fs::rename(dir.join(format!("{name}.gpl")), dir.join(format!("{new}.gpl"))).map_err(|e| format!("Cannot rename the palette: {e}"))?;
    }
    user.save(&palette)?;
    user.list[i] = Arc::new(palette);
    Ok(())
}

/// 刪除使用者調色盤與它的檔案(`gimp_data_delete_from_disk`)。
pub fn delete_palette(name: &str) -> Result<(), String> {
    let mut user = USER.write().unwrap();
    let Some(i) = user.list.iter().position(|p| p.name == name) else {
        return Err("This palette is read-only".into());
    };
    if let Some(dir) = &user.dir {
        std::fs::remove_file(dir.join(format!("{name}.gpl"))).map_err(|e| format!("Cannot delete the palette: {e}"))?;
    }
    user.list.remove(i);
    Ok(())
}

/// 把顏色加到使用者調色盤的最後(`gimp_palette_add_entry`)並存檔。
pub fn add_palette_color(name: &str, rgb: [u8; 3]) -> Result<(), String> {
    edit_palette(name, |p| {
        p.colors.push(PaletteColor { rgb, name: "Untitled".into() });
        Ok(())
    })
}

/// C 的 `atoi`:前導空白、可有正負號、取開頭的數字,沒有就是 0。
fn atoi(s: &str) -> i32 {
    let s = s.trim_start();
    let (neg, digits) = match s.strip_prefix('-') {
        Some(d) => (true, d),
        None => (false, s.strip_prefix('+').unwrap_or(s)),
    };
    let n = digits.chars().take_while(char::is_ascii_digit).fold(0i64, |n, c| (n * 10 + c as i64 - '0' as i64).min(i32::MAX as i64));
    (if neg { -n } else { n }) as i32
}

/// 使用者存下的漸層:整個程式共用一份;沒有設定資料夾時只留在記憶體。
static USER_GRADIENTS: RwLock<(Option<PathBuf>, Vec<Arc<Gradient>>)> = RwLock::new((None, Vec::new()));

/// 設定使用者漸層的資料夾並讀入其中的 `.ggr`(名稱以檔名為準)。
pub fn set_user_gradient_dir(dir: PathBuf) {
    let mut list: Vec<Arc<Gradient>> = std::fs::read_dir(&dir)
        .into_iter()
        .flatten()
        .filter_map(|entry| {
            let path = entry.ok()?.path();
            if path.extension()?.to_str()? != "ggr" {
                return None;
            }
            let stem = path.file_stem()?.to_str()?.to_owned();
            let text = std::fs::read_to_string(&path).ok()?;
            Gradient::parse_ggr(&text, &stem).ok().map(|g| Arc::new(Gradient { name: stem, ..g }))
        })
        .collect();
    list.sort_by(|a, b| a.name.cmp(&b.name));
    *USER_GRADIENTS.write().unwrap() = (Some(dir), list);
}

/// 使用者的(在前)與內建的漸層。
pub fn gradients() -> Vec<Arc<Gradient>> {
    USER_GRADIENTS.read().unwrap().1.iter().chain(EXTRA_GRADIENTS.read().unwrap().iter()).chain(&all().gradients).cloned().collect()
}

pub fn gradient(name: &str) -> Option<Arc<Gradient>> {
    gradients().into_iter().find(|g| g.name == name)
}

/// 把編輯過的漸層存成新的使用者漸層,名稱是沒有用過的 "Custom"。
pub fn save_gradient(g: &Gradient) -> Result<Arc<Gradient>, String> {
    let taken: Vec<String> = gradients().iter().map(|g| g.name.clone()).collect();
    let name = std::iter::once("Custom".to_owned())
        .chain((2..).map(|i| format!("Custom {i}")))
        .find(|n| !taken.contains(n))
        .expect("endless");
    let g = Arc::new(Gradient { name, ..g.clone() });
    let mut user = USER_GRADIENTS.write().unwrap();
    if let Some(dir) = &user.0 {
        std::fs::create_dir_all(dir)
            .and_then(|_| std::fs::write(dir.join(format!("{}.ggr", g.name)), g.to_ggr()))
            .map_err(|e| format!("Cannot save the gradient: {e}"))?;
    }
    user.1.insert(0, g.clone());
    Ok(g)
}

/// 只有使用者自己的漸層可以就地改(GIMP:`gimp_data_is_writable`)。
pub fn writable_gradient(name: &str) -> bool {
    USER_GRADIENTS.read().unwrap().1.iter().any(|g| g.name == name)
}

/// 「Modify active gradient」:用編輯後的內容蓋掉同名的使用者漸層與它的檔案。
pub fn overwrite_gradient(g: &Gradient) -> Result<(), String> {
    let mut user = USER_GRADIENTS.write().unwrap();
    let Some(i) = user.1.iter().position(|old| old.name == g.name) else { return Err(format!("The gradient {} cannot be changed", g.name)) };
    if let Some(dir) = &user.0 {
        std::fs::write(dir.join(format!("{}.ggr", g.name)), g.to_ggr()).map_err(|e| format!("Cannot save the gradient: {e}"))?;
    }
    user.1[i] = Arc::new(g.clone());
    Ok(())
}

/// 使用者的圖樣(`.pat`):檔案路徑與內容。
static USER_PATTERNS: RwLock<(Option<PathBuf>, Vec<(PathBuf, Arc<Pattern>)>)> = RwLock::new((None, Vec::new()));

/// 設定使用者圖樣的資料夾並讀入其中的 `.pat`(名稱取檔頭裡的,重複時加「 #n」)。
pub fn set_user_pattern_dir(dir: PathBuf) {
    let mut paths: Vec<PathBuf> = std::fs::read_dir(&dir).into_iter().flatten().filter_map(|e| Some(e.ok()?.path())).filter(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("pat"))).collect();
    paths.sort();
    let mut user = USER_PATTERNS.write().unwrap();
    *user = (Some(dir), Vec::new());
    for path in paths {
        let Ok(mut p) = std::fs::read(&path).map_err(|e| e.to_string()).and_then(|b| Pattern::parse_pat(&b)) else { continue };
        p.name = unused(&p.name, " #", &user.1.iter().map(|(_, p)| p.name.clone()).chain(all().patterns.iter().map(|p| p.name.clone())).collect::<Vec<_>>());
        user.1.push((path, Arc::new(p)));
    }
}

/// 使用者的(在前)與內建的圖樣。
pub fn patterns() -> Vec<Arc<Pattern>> {
    USER_PATTERNS.read().unwrap().1.iter().map(|(_, p)| p).chain(EXTRA_PATTERNS.read().unwrap().iter()).chain(&all().patterns).cloned().collect()
}

pub fn pattern(name: &str) -> Option<Arc<Pattern>> {
    patterns().into_iter().find(|p| p.name == name)
}

/// `name`,已被使用時加上 `separator` 與最小的沒用過的號碼。
fn unused(name: &str, separator: &str, taken: &[String]) -> String {
    let free = |n: &str| !taken.iter().any(|t| t.eq_ignore_ascii_case(n));
    std::iter::once(name.to_owned()).chain((1..).map(|i| format!("{name}{separator}{i}"))).find(|n| free(n)).expect("endless")
}

/// 可以當檔名的資源名稱。
fn valid_name(name: &str) -> bool {
    !name.is_empty() && !name.starts_with('.') && !name.chars().any(|c| c.is_control() || "\\/:*?\"<>|".contains(c))
}

/// 匯入的資源種類與它在清單裡的名稱。
#[derive(Debug, PartialEq, Eq)]
pub enum Imported {
    Pattern(String),
    Gradient(String),
    Palette(String),
}

/// 把 `.pat` / `.ggr` / `.gpl` 讀進使用者資料夾。
pub fn import(path: &std::path::Path) -> Result<Imported, String> {
    let extension = path.extension().and_then(|x| x.to_str()).map(str::to_ascii_lowercase).unwrap_or_default();
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("Imported").to_owned();
    let data = std::fs::read(path).map_err(|e| format!("Cannot read the file: {e}"))?;
    let text = || String::from_utf8(data.clone()).map_err(|_| "The file is not text".to_owned());
    let write = |dir: &Option<PathBuf>, file: String, bytes: &[u8]| -> Result<PathBuf, String> {
        let Some(dir) = dir else { return Ok(PathBuf::from(file)) };
        std::fs::create_dir_all(dir).and_then(|_| std::fs::write(dir.join(&file), bytes)).map_err(|e| format!("Cannot save the file: {e}"))?;
        Ok(dir.join(file))
    };
    match extension.as_str() {
        "pat" => {
            let mut p = Pattern::parse_pat(&data)?;
            p.name = unused(&p.name, " #", &patterns().iter().map(|p| p.name.clone()).collect::<Vec<_>>());
            let mut user = USER_PATTERNS.write().unwrap();
            // 檔名另外找沒用過的:兩個檔案的檔頭名稱與檔名互不相干。
            let used: Vec<String> = user.1.iter().filter_map(|(p, _)| p.file_stem()?.to_str().map(str::to_owned)).collect();
            let file = write(&user.0, format!("{}.pat", unused(&stem, "-", &used)), &data)?;
            let name = p.name.clone();
            user.1.insert(0, (file, Arc::new(p)));
            Ok(Imported::Pattern(name))
        }
        "ggr" => {
            let g = Gradient::parse_ggr(&text()?, &stem).map_err(|e| format!("Cannot read the gradient: {e}"))?;
            let name = unused(&stem, " ", &gradients().iter().map(|g| g.name.clone()).collect::<Vec<_>>());
            add_gradient(Gradient { name: name.clone(), ..g })?;
            Ok(Imported::Gradient(name))
        }
        "gpl" | "pal" | "act" | "aco" | "acb" | "ase" | "css" | "sbz" => {
            let p = crate::palette_formats::parse(&data, &extension, &stem)?;
            let name = unused(&stem, " ", &palettes().iter().map(|p| p.name.clone()).collect::<Vec<_>>());
            add_palette(Palette { name: name.clone(), ..p })?;
            Ok(Imported::Palette(name))
        }
        _ => Err("Only patterns (.pat), gradients (.ggr) and palettes (.gpl, .pal, .act, .aco, .acb, .ase, .css, .sbz) can be imported".into()),
    }
}

/// 刪除使用者圖樣與它的檔案。
pub fn delete_pattern(name: &str) -> Result<(), String> {
    let mut user = USER_PATTERNS.write().unwrap();
    let Some(i) = user.1.iter().position(|(_, p)| p.name == name) else {
        return Err("This pattern is read-only".into());
    };
    if user.0.is_some() {
        std::fs::remove_file(&user.1[i].0).map_err(|e| format!("Cannot delete the pattern: {e}"))?;
    }
    user.1.remove(i);
    Ok(())
}

/// 把使用者圖樣寫進資料夾(檔名取沒用過的),放在清單最前面。
fn add_pattern(p: Pattern) -> Result<(), String> {
    let mut user = USER_PATTERNS.write().unwrap();
    let used: Vec<String> = user.1.iter().filter_map(|(p, _)| p.file_stem()?.to_str().map(str::to_owned)).collect();
    let stem: String = p.name.chars().map(|c| if c.is_control() || "\\/:*?\"<>|".contains(c) { '-' } else { c }).collect();
    let file = format!("{}.pat", unused(stem.trim_start_matches('.'), "-", &used));
    let path = match &user.0 {
        Some(dir) => {
            let path = dir.join(file);
            std::fs::create_dir_all(dir).and_then(|_| std::fs::write(&path, p.to_pat())).map_err(|e| format!("Cannot save the pattern: {e}"))?;
            path
        }
        None => PathBuf::from(file),
    };
    user.1.insert(0, (path, Arc::new(p)));
    Ok(())
}

/// 任何圖樣(含內建)的使用者複本「… copy」(`gimp_data_factory_data_duplicate`)。
pub fn duplicate_pattern(name: &str) -> Result<String, String> {
    let p = pattern(name).ok_or("There is no such pattern")?;
    let copy = unused(&format!("{name} copy"), " ", &patterns().iter().map(|p| p.name.clone()).collect::<Vec<_>>());
    add_pattern(Pattern { name: copy.clone(), ..(*p).clone() })?;
    Ok(copy)
}

/// 改使用者圖樣的名稱(名稱存在 `.pat` 檔頭,檔名不動)。
pub fn rename_pattern(name: &str, new: &str) -> Result<(), String> {
    let new = new.trim();
    if new == name {
        return Ok(());
    }
    if new.is_empty() || new.len() >= 256 {
        return Err("This is not a valid pattern name".into());
    }
    if patterns().iter().any(|p| p.name.eq_ignore_ascii_case(new) && p.name != name) {
        return Err("A pattern with this name already exists".into());
    }
    let mut user = USER_PATTERNS.write().unwrap();
    let dir = user.0.is_some();
    let Some((path, slot)) = user.1.iter_mut().find(|(_, p)| p.name == name) else {
        return Err("This pattern is read-only".into());
    };
    let renamed = Pattern { name: new.to_owned(), ..(**slot).clone() };
    if dir {
        std::fs::write(path, renamed.to_pat()).map_err(|e| format!("Cannot save the pattern: {e}"))?;
    }
    *slot = Arc::new(renamed);
    Ok(())
}

/// 使用者調色盤第 `index` 個顏色的名稱(`gimp_palette_set_entry_name`)。
pub fn set_palette_color_name(name: &str, index: usize, new: &str) -> Result<(), String> {
    edit_palette(name, |p| {
        p.colors.get_mut(index).ok_or("No colour is selected")?.name = new.replace(['\n', '\r'], " ").trim().to_owned();
        Ok(())
    })
}

/// 面板每列幾格(`gimp_palette_set_columns`,0 = 由面板決定,最多 64)。
pub fn set_palette_columns(name: &str, columns: u32) -> Result<(), String> {
    edit_palette(name, |p| {
        p.columns = columns.min(64);
        Ok(())
    })
}

/// 加一個使用者調色盤,名稱重複時補上序號;回傳實際名稱。
pub fn add_new_palette(p: Palette) -> Result<String, String> {
    let name = unused(&p.name, " ", &palettes().iter().map(|p| p.name.clone()).collect::<Vec<_>>());
    add_palette(Palette { name: name.clone(), ..p })?;
    Ok(name)
}

fn add_palette(p: Palette) -> Result<(), String> {
    let mut user = USER.write().unwrap();
    user.save(&p)?;
    user.list.insert(0, Arc::new(p));
    Ok(())
}

/// 任何調色盤(含內建)的可編輯複本,名稱是「… copy」(`gimp_data_factory_data_duplicate`)。
pub fn duplicate_palette(name: &str) -> Result<String, String> {
    let p = palette(name).ok_or("There is no such palette")?;
    let copy = unused(&format!("{name} copy"), " ", &palettes().iter().map(|p| p.name.clone()).collect::<Vec<_>>());
    add_palette(Palette { name: copy.clone(), ..(*p).clone() })?;
    Ok(copy)
}

/// 色盤排序的通道(`plug-ins/python/palette-sort.py` 的 `AVAILABLE_CHANNELS`;Lab、LCh 與 Random 未做)。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SortChannel {
    Red,
    Green,
    Blue,
    Luma,
    Hue,
    Saturation,
    Value,
    SaturationHsl,
    LightnessHsl,
    /// 原本的順序(遞減即反轉)。
    Index,
    Random,
    LightnessLab,
    ALab,
    BLab,
    ChromaLch,
    HueLch,
}

impl SortChannel {
    /// R、G、B、Luma 是線性光(`GeglColor.get_rgba`),HSV、HSL 是 sRGB 值。Luma 那行原始碼把藍色寫成綠色,照舊。
    fn of(self, rgb: [u8; 3], index: usize) -> f64 {
        let srgb = rgb.map(|v| f64::from(v) / 255.0);
        let linear = |v: f64| if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) };
        let max = srgb[0].max(srgb[1]).max(srgb[2]);
        let min = srgb[0].min(srgb[1]).min(srgb[2]);
        let hsv = || gimp_engine_mem::rgb_to_hsv(srgb.map(|v| v as f32));
        match self {
            SortChannel::Red => linear(srgb[0]),
            SortChannel::Green => linear(srgb[1]),
            SortChannel::Blue => linear(srgb[2]),
            SortChannel::Luma => 0.30 * linear(srgb[0]) + 0.59 * linear(srgb[1]) + 0.11 * linear(srgb[1]),
            SortChannel::Hue => f64::from(hsv()[0]),
            SortChannel::Saturation => f64::from(hsv()[1]),
            SortChannel::Value => f64::from(hsv()[2]),
            SortChannel::SaturationHsl => {
                let d = 1.0 - (max + min - 1.0).abs();
                if d <= 0.0 { 0.0 } else { (max - min) / d }
            }
            SortChannel::LightnessHsl => (max + min) / 2.0,
            SortChannel::Index => index as f64,
            // `randint(0, count)`:每次排序順序不同。
            SortChannel::Random => {
                use std::hash::{BuildHasher, Hasher};
                (std::collections::hash_map::RandomState::new().build_hasher().finish() >> 11) as f64
            }
            SortChannel::LightnessLab | SortChannel::ALab | SortChannel::BLab | SortChannel::ChromaLch | SortChannel::HueLch => {
                let [l, a, b] = gimp_engine::color::rgb_to_lab(srgb.map(|v| linear(v) as f32)).map(f64::from);
                match self {
                    SortChannel::LightnessLab => l,
                    SortChannel::ALab => a,
                    SortChannel::BLab => b,
                    SortChannel::ChromaLch => a.hypot(b),
                    _ => b.atan2(a).to_degrees().rem_euclid(360.0),
                }
            }
        }
    }
}

/// 排序整個色盤(GIMP 的 *All*,次要鍵是預設的 Saturation 遞增,量化 0)。唯讀的色盤先複製再排;回傳排好的色盤名稱。
pub fn sort_palette(name: &str, channel: SortChannel, ascending: bool) -> Result<String, String> {
    let name = if USER.read().unwrap().list.iter().any(|p| p.name == name) { name.to_owned() } else { duplicate_palette(name)? };
    edit_palette(&name, |p| {
        // 量化 0 的顆粒是 0.00001。
        let grain = |v: f64| v - v.rem_euclid(0.00001);
        let mut keyed: Vec<((f64, f64), PaletteColor)> = std::mem::take(&mut p.colors)
            .into_iter()
            .enumerate()
            .map(|(i, c)| {
                let first = if channel == SortChannel::Index { i as f64 } else { grain(channel.of(c.rgb, i)) };
                ((if ascending { first } else { -first }, grain(SortChannel::Saturation.of(c.rgb, i))), c)
            })
            .collect();
        keyed.sort_by(|a, b| a.0.0.total_cmp(&b.0.0).then(a.0.1.total_cmp(&b.0.1)));
        p.colors = keyed.into_iter().map(|k| k.1).collect();
        Ok(())
    })?;
    Ok(name)
}

/// `gimp_gradient_new`:一個黑到白的線性分段,名稱是沒用過的 "Untitled"。
pub fn new_gradient() -> Result<String, String> {
    let name = unused("Untitled", " ", &gradients().iter().map(|g| g.name.clone()).collect::<Vec<_>>());
    add_gradient(Gradient { name: name.clone(), ..Gradient::fg_to_bg() })?;
    Ok(name)
}

/// `gimp_gradient_save_pov`:每個分段寫左、中(兩端平均)、右三點;POV-Ray 的第四個值是透明度。
/// 前景 / 背景色端點用分段裡存的固定色。
pub fn gradient_to_pov(g: &Gradient) -> String {
    let mut out = "/* color_map file created by GIMP */\n/* https://www.gimp.org/          */\ncolor_map {\n".to_owned();
    for seg in &g.segments {
        let (l, r) = (seg.left_color, seg.right_color);
        let mid = gimp_engine::Rgba { r: (l.r + r.r) / 2.0, g: (l.g + r.g) / 2.0, b: (l.b + r.b) / 2.0, a: (l.a + r.a) / 2.0 };
        for (at, c) in [(seg.left, l), (seg.middle, mid), (seg.right, r)] {
            out += &format!("\t[{at} color rgbt <{}, {}, {}, {}>]\n", c.r, c.g, c.b, 1.0 - c.a);
        }
    }
    out + "} /* color_map */\n"
}

/// `gradients-save-as-css.py`:每段兩個色標(與前一個相同的左端略過),行寬約 77 折行;不含透明度(同 GIMP)。
pub fn gradient_to_css(g: &Gradient) -> String {
    let rgb = |c: gimp_engine::Rgba| format!("rgb({},{},{})", (255.0 * c.r) as i32, (255.0 * c.g) as i32, (255.0 * c.b) as i32);
    let mut stops: Vec<String> = Vec::new();
    let mut last = String::new();
    for seg in &g.segments {
        let left = format!("{} {}%", rgb(seg.left_color), (100.0 * seg.left) as i32);
        if left != last {
            stops.push(left);
        }
        last = format!("{} {}%", rgb(seg.right_color), (100.0 * seg.right) as i32);
        stops.push(last.clone());
    }
    let text = format!("background-image: linear-gradient(top, {});\n", stops.join(", "));
    let (mut counter, mut out) = (0, Vec::new());
    for token in text.split(',') {
        let mut token = token.to_owned();
        if counter + token.len() > 77 {
            token = format!("\n    {token}");
            counter = 4;
        }
        counter = match token.rsplit_once('\n') {
            Some((_, tail)) => tail.len() + 1,
            None => counter + token.len() + 1,
        };
        out.push(token);
    }
    out.join(",")
}

/// `palette-to-gradient.py`:色盤變成等分的線性漸層;重複版多一段接回第一色。漸層沿用色盤名稱。
pub fn palette_to_gradient(name: &str, repeating: bool) -> Result<String, String> {
    let p = palette(name).ok_or("There is no such palette")?;
    let count = p.colors.len();
    let segments = if repeating { count } else { count.saturating_sub(1) };
    if segments == 0 {
        return Err("The palette needs at least two colors".into());
    }
    let color = |i: usize| {
        let [r, g, b] = p.colors[i % count].rgb.map(|v| f32::from(v) / 255.0);
        gimp_engine::Rgba { r, g, b, a: 1.0 }
    };
    let mut gradient = (*gradient(DEFAULT_GRADIENT).ok_or("There is no such gradient")?).clone();
    gradient.name = unused(name, " ", &gradients().iter().map(|g| g.name.clone()).collect::<Vec<_>>());
    gradient.segments = (0..segments)
        .map(|i| {
            let (left, right) = (i as f64 / segments as f64, (i + 1) as f64 / segments as f64);
            gimp_engine::gradient::Segment {
                left,
                middle: (left + right) / 2.0,
                right,
                left_color: color(i),
                right_color: color(i + 1),
                left_type: gimp_engine::gradient::EndColor::Fixed,
                right_type: gimp_engine::gradient::EndColor::Fixed,
                kind: gimp_engine::gradient::SegmentType::Linear,
                color: gimp_engine::gradient::SegmentColor::Rgb,
            }
        })
        .collect();
    let new = gradient.name.clone();
    add_gradient(gradient)?;
    Ok(new)
}

/// `palette-offset.py`:顏色往後輪轉 `amount` 格;唯讀的色盤先複製一份。回傳改到的色盤名稱。
pub fn offset_palette(name: &str, amount: i64) -> Result<String, String> {
    let target = if USER.read().unwrap().list.iter().any(|p| p.name == name) { name.to_owned() } else { duplicate_palette(name)? };
    edit_palette(&target, |p| {
        if !p.colors.is_empty() {
            let shift = amount.rem_euclid(p.colors.len() as i64) as usize;
            p.colors.rotate_right(shift);
        }
        Ok(())
    })?;
    Ok(target)
}

/// `palette-export-as-kpl.py`:Krita 的色盤(不壓縮的 zip),顏色以 F32 記。
pub fn palette_to_kpl(p: &Palette) -> Vec<u8> {
    let escape = |s: &str| s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;");
    let columns = if p.columns == 0 { 16 } else { p.columns as usize };
    let mut xml = format!("<ColorSet name=\"{}\" version=\"1.0\" readonly=\"false\" columns=\"{columns}\">", escape(&p.name));
    for (i, c) in p.colors.iter().enumerate() {
        let [r, g, b] = c.rgb.map(|v| f32::from(v) / 255.0);
        xml += &format!(
            "<ColorSetEntry name=\"{}\" id=\"{}\" bitdepth=\"F32\" spot=\"false\"><RGB r=\"{r}\" g=\"{g}\" b=\"{b}\" /><Position row=\"{}\" column=\"{}\" /></ColorSetEntry>",
            escape(&c.name),
            i + 1,
            i / columns,
            i % columns
        );
    }
    xml += "</ColorSet>";
    gimp_engine_mem::write_zip(&[("mimetype".into(), b"application/x-krita-palette".to_vec()), ("colorset.xml".into(), xml.into_bytes())])
}

/// 兩個色盤接成一個新的使用者色盤(GIMP 的 Merge Palettes)。
pub fn merge_palettes(first: &str, second: &str) -> Result<String, String> {
    let (Some(a), Some(b)) = (palette(first), palette(second)) else { return Err("There is no such palette".into()) };
    let name = unused("Merged", " ", &palettes().iter().map(|p| p.name.clone()).collect::<Vec<_>>());
    let colors = a.colors.iter().chain(&b.colors).cloned().collect();
    add_palette(Palette { name: name.clone(), columns: a.columns, colors })?;
    Ok(name)
}

/// 資源種類(面板上的 Copy Location / Open as Image)。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResourceKind {
    Pattern,
    Gradient,
    Palette,
    Brush,
}

/// 使用者資源的檔案;內建與額外資料夾的回 `None`。
pub fn resource_file(kind: ResourceKind, name: &str) -> Option<PathBuf> {
    match kind {
        ResourceKind::Brush => crate::brush_file(name),
        ResourceKind::Pattern => USER_PATTERNS.read().unwrap().1.iter().find(|(_, p)| p.name == name).map(|(path, _)| path.clone()),
        ResourceKind::Gradient => {
            let user = USER_GRADIENTS.read().unwrap();
            user.1.iter().any(|g| g.name == name).then(|| user.0.as_ref().map(|d| d.join(format!("{name}.ggr")))).flatten()
        }
        ResourceKind::Palette => {
            let user = USER.read().unwrap();
            user.list.iter().any(|p| p.name == name).then(|| user.dir.as_ref().map(|d| d.join(format!("{name}.gpl")))).flatten()
        }
    }
}

/// 重新讀使用者資料夾(面板的 Refresh)。
pub fn refresh(kind: ResourceKind) {
    let dir = match kind {
        // 筆刷屬於工作階段,由 `Intent::RefreshBrushes` 重讀。
        ResourceKind::Brush => return,
        ResourceKind::Pattern => USER_PATTERNS.read().unwrap().0.clone(),
        ResourceKind::Gradient => USER_GRADIENTS.read().unwrap().0.clone(),
        ResourceKind::Palette => USER.read().unwrap().dir.clone(),
    };
    let Some(dir) = dir else { return };
    match kind {
        ResourceKind::Pattern => set_user_pattern_dir(dir),
        ResourceKind::Gradient => set_user_gradient_dir(dir),
        ResourceKind::Palette => set_user_palette_dir(dir),
        ResourceKind::Brush => {}
    }
}

fn add_gradient(g: Gradient) -> Result<(), String> {
    let mut user = USER_GRADIENTS.write().unwrap();
    if let Some(dir) = &user.0 {
        std::fs::create_dir_all(dir)
            .and_then(|_| std::fs::write(dir.join(format!("{}.ggr", g.name)), g.to_ggr()))
            .map_err(|e| format!("Cannot save the gradient: {e}"))?;
    }
    user.1.insert(0, Arc::new(g));
    Ok(())
}

pub fn duplicate_gradient(name: &str) -> Result<String, String> {
    let g = gradient(name).ok_or("There is no such gradient")?;
    let copy = unused(&format!("{name} copy"), " ", &gradients().iter().map(|g| g.name.clone()).collect::<Vec<_>>());
    add_gradient(Gradient { name: copy.clone(), ..(*g).clone() })?;
    Ok(copy)
}

/// 刪除使用者漸層與它的檔案。
pub fn delete_gradient(name: &str) -> Result<(), String> {
    let mut user = USER_GRADIENTS.write().unwrap();
    let Some(i) = user.1.iter().position(|g| g.name == name) else {
        return Err("This gradient is read-only".into());
    };
    if let Some(dir) = &user.0 {
        std::fs::remove_file(dir.join(format!("{name}.ggr"))).map_err(|e| format!("Cannot delete the gradient: {e}"))?;
    }
    user.1.remove(i);
    Ok(())
}

pub fn rename_gradient(name: &str, new: &str) -> Result<(), String> {
    let new = new.trim();
    if new == name {
        return Ok(());
    }
    if !valid_name(new) {
        return Err("This is not a valid gradient name".into());
    }
    if gradients().iter().any(|g| g.name != name && g.name.eq_ignore_ascii_case(new)) {
        return Err("A gradient with this name already exists".into());
    }
    let mut user = USER_GRADIENTS.write().unwrap();
    let Some(i) = user.1.iter().position(|g| g.name == name) else {
        return Err("This gradient is read-only".into());
    };
    let g = Gradient { name: new.to_owned(), ..(*user.1[i]).clone() };
    if let Some(dir) = &user.0 {
        std::fs::rename(dir.join(format!("{name}.ggr")), dir.join(format!("{new}.ggr")))
            .and_then(|_| std::fs::write(dir.join(format!("{new}.ggr")), g.to_ggr()))
            .map_err(|e| format!("Cannot rename the gradient: {e}"))?;
    }
    user.1[i] = Arc::new(g);
    Ok(())
}

/// 一次載入、之後唯讀的資源。
pub struct Resources {
    pub gradients: Vec<Arc<Gradient>>,
    pub palettes: Vec<Arc<Palette>>,
    pub patterns: Vec<Arc<Pattern>>,
}

pub const DEFAULT_GRADIENT: &str = "FG to BG (RGB)";
pub const DEFAULT_PALETTE: &str = "Default";
/// GIMP 的預設圖樣是 "Pine"(不在這裡),取第一張內建圖樣。
pub const DEFAULT_PATTERN: &str = "Checks";

impl Resources {
    pub fn builtin() -> Self {
        let stem = |f: &str| f.rsplit_once('.').map_or(f, |(s, _)| s).replace('_', " ");
        let mut gradients = vec![Arc::new(Gradient::fg_to_bg()), Arc::new(Gradient::fg_to_transparent())];
        gradients.extend(builtin_data::GRADIENTS.iter().filter_map(|(f, t)| Gradient::parse_ggr(t, &stem(f)).ok()).map(Arc::new));
        let palettes = builtin_data::PALETTES.iter().filter_map(|(f, t)| Palette::parse_gpl(t, &stem(f)).ok()).map(Arc::new).collect();
        Self { gradients, palettes, patterns: builtin_patterns().into_iter().map(Arc::new).collect() }
    }

    pub fn gradient(&self, name: &str) -> Option<&Arc<Gradient>> {
        self.gradients.iter().find(|g| g.name == name)
    }

    pub fn palette(&self, name: &str) -> Option<&Arc<Palette>> {
        self.palettes.iter().find(|p| p.name == name)
    }

    pub fn pattern(&self, name: &str) -> Option<&Arc<Pattern>> {
        self.patterns.iter().find(|p| p.name == name)
    }
}

/// 漸層在位置 0..1 排成 `n` 格的 RGBA8 預覽(前景 / 背景色端點用 `fg` / `bg`;透明部分疊在棋盤格上)。
pub fn gradient_strip(g: &Gradient, n: usize, h: usize, fg: Rgba, bg: Rgba) -> Vec<u8> {
    let mut out = Vec::with_capacity(n * h * 4);
    for y in 0..h {
        for x in 0..n {
            let c = g.color_at((x as f64 + 0.5) / n as f64, false, fg, bg);
            let check = if ((x / 4) + (y / 4)) % 2 == 0 { 0.8 } else { 0.55 };
            let mix = |v: f32| ((v * c.a + check * (1.0 - c.a)).clamp(0.0, 1.0) * 255.0).round() as u8;
            out.extend([mix(c.r), mix(c.g), mix(c.b), 255]);
        }
    }
    out
}

fn tile(name: &str, w: u32, h: u32, f: impl Fn(u32, u32) -> [u8; 4]) -> Pattern {
    let mut rgba = Vec::with_capacity((w * h * 4) as usize);
    for y in 0..h {
        for x in 0..w {
            rgba.extend(f(x, y));
        }
    }
    Pattern { name: name.into(), w, h, rgba }
}

fn builtin_patterns() -> Vec<Pattern> {
    let grey = |v: u8| [v, v, v, 255];
    vec![
        tile("Checks", 32, 32, |x, y| grey(if (x / 16 + y / 16) % 2 == 0 { 255 } else { 128 })),
        tile("Stripes", 16, 16, |x, _| grey(if x < 8 { 255 } else { 90 })),
        tile("Lines", 16, 16, |_, y| grey(if y < 8 { 255 } else { 90 })),
        tile("Dots", 16, 16, |x, y| {
            let (dx, dy) = (x as f32 - 7.5, y as f32 - 7.5);
            grey(if dx * dx + dy * dy < 25.0 { 60 } else { 235 })
        }),
        tile("Grid", 16, 16, |x, y| grey(if x == 0 || y == 0 { 100 } else { 245 })),
        tile("Diagonal", 16, 16, |x, y| grey(if (x + y) % 16 < 4 { 80 } else { 240 })),
        // 磚牆:兩列磚,下列錯開半塊,灰縫 1 px。
        tile("Bricks", 32, 32, |x, y| grey(if y % 16 == 0 || (x + if y < 16 { 0 } else { 16 }) % 32 == 0 { 210 } else { 120 })),
        tile("Weave", 16, 16, |x, y| {
            let (along, across) = if (x / 8 + y / 8) % 2 == 0 { (x, y) } else { (y, x) };
            grey(if across % 8 == 0 { 70 } else { 150 + (along % 8) as u8 * 12 })
        }),
        tile("Crosshatch", 16, 16, |x, y| grey(if (x + y) % 8 == 0 || (x + 16 - y) % 8 == 0 { 70 } else { 240 })),
        // 固定的雜訊(整數雜湊),接縫看不出重複。
        tile("Noise", 64, 64, |x, y| {
            let h = (x.wrapping_mul(374_761_393) ^ y.wrapping_mul(668_265_263)).wrapping_mul(1_274_126_177);
            grey((h >> 24) as u8)
        }),
    ]
}

/// 系統安裝的字型家族名稱(排序、不重複)。要掃描字型資料夾,放在背景執行緒做。
pub fn system_fonts() -> Vec<String> {
    let mut db = fontdb::Database::new();
    db.load_system_fonts();
    let mut names: Vec<String> = db.faces().filter_map(|f| f.families.first().map(|(n, _)| n.clone())).collect();
    names.sort_by_key(|n| n.to_lowercase());
    names.dedup();
    names
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_palette_becomes_a_gradient_that_saves_as_css() {
        add_palette(Palette { name: "zz css".into(), columns: 0, colors: [[255, 0, 0], [0, 0, 255]].map(|rgb| PaletteColor { rgb, name: "c".into() }).to_vec() }).unwrap();
        let name = palette_to_gradient("zz css", true).unwrap();
        let css = gradient_to_css(&gradient(&name).unwrap());
        assert_eq!(css, "background-image: linear-gradient(top, rgb(255,0,0) 0%, rgb(0,0,255) 50%,\n     rgb(255,0,0) 100%);\n");
        offset_palette("zz css", 1).unwrap();
        assert_eq!(palette("zz css").unwrap().colors[0].rgb, [0, 0, 255]);
    }

    #[test]
    fn the_bundled_data_all_loads() {
        let r = Resources::builtin();
        assert_eq!(r.gradients.len(), 2 + builtin_data::GRADIENTS.len(), "every gradient file parses");
        assert_eq!(r.palettes.len(), builtin_data::PALETTES.len(), "every palette file parses");
        assert!(r.gradient(DEFAULT_GRADIENT).is_some() && r.palette(DEFAULT_PALETTE).is_some() && r.pattern(DEFAULT_PATTERN).is_some());
    }

    #[test]
    fn a_gpl_file_is_read_like_gimp_does() {
        let p = Palette::parse_gpl("GIMP Palette\nName: Mine\nColumns: 4\n# comment\n255 0 0\tRed\n  0 300 -5 \n\n10 20\n", "f").unwrap();
        assert_eq!((p.name.as_str(), p.columns), ("Mine", 4));
        // 超出範圍夾到 0..255、沒有名稱是 Untitled、缺少的分量是 0。
        let got: Vec<_> = p.colors.iter().map(|c| (c.rgb, c.name.as_str())).collect();
        assert_eq!(got, [([255, 0, 0], "Red"), ([0, 255, 0], "Untitled"), ([10, 20, 0], "Untitled")]);
        assert!(Palette::parse_gpl("nope", "f").is_err());
        // 舊格式沒有 Name:,用檔名;欄數超出 0..256 退回 0。
        let old = Palette::parse_gpl("GIMP Palette\n1 2 3 x\n", "old").unwrap();
        assert_eq!(old.name, "old");
        assert_eq!(Palette::parse_gpl("GIMP Palette\nName: a\nColumns: 999\n", "f").unwrap().columns, 0);
    }

    #[test]
    fn the_default_palette_starts_with_gimps_colours() {
        let r = Resources::builtin();
        let d = r.palette(DEFAULT_PALETTE).unwrap();
        assert_eq!((d.colors[0].rgb, d.colors[0].name.as_str()), ([255, 0, 0], "Red"));
    }

    #[test]
    fn a_gradient_strip_runs_across_and_shows_transparency_as_a_checkerboard() {
        let (fg, bg) = (Rgba { r: 1.0, g: 0.0, b: 0.0, a: 1.0 }, Rgba { r: 0.0, g: 0.0, b: 1.0, a: 1.0 });
        let s = gradient_strip(&Gradient::fg_to_bg(), 8, 1, fg, bg);
        assert!(s[0] > 200 && s[2] < 60 && s[28] < 60 && s[30] > 200, "{s:?}");
        let t = gradient_strip(&Gradient::fg_to_transparent(), 64, 8, fg, bg);
        // 右端完全透明:看到的是棋盤格的灰,相鄰格不同。
        let last_row = &t[..64 * 4];
        assert!(last_row[(60) * 4 + 1] > 100 && last_row[(60) * 4 + 1] != last_row[(56) * 4 + 1]);
    }
}

/// 程式內建的資源,第一次用到時載入。
pub fn all() -> &'static Resources {
    static ALL: std::sync::OnceLock<Resources> = std::sync::OnceLock::new();
    ALL.get_or_init(Resources::builtin)
}

#[cfg(test)]
mod sort_tests {
    use super::*;

    #[test]
    fn a_palette_sorts_like_the_gimp_plug_in() {
        let p = Palette::parse_gpl("GIMP Palette\nName: zz sort\n0 0 255 b\n0 255 0 g\n255 0 0 r\n", "zz").unwrap();
        add_palette(p).unwrap();
        let names = || palette("zz sort").unwrap().colors.iter().map(|c| c.name.clone()).collect::<String>();
        // Luma 的藍色項寫成綠色:r = 0.30、g = 0.70、b = 0。
        sort_palette("zz sort", SortChannel::Luma, true).unwrap();
        assert_eq!(names(), "brg");
        sort_palette("zz sort", SortChannel::Hue, false).unwrap();
        assert_eq!(names(), "bgr");
        sort_palette("zz sort", SortChannel::Index, false).unwrap();
        assert_eq!(names(), "rgb");
    }
}

/// Preferences > Folders 指定的額外資料夾裡讀到的資源(唯讀,排在使用者的之後、內建的之前)。
static EXTRA_PALETTES: RwLock<Vec<Arc<Palette>>> = RwLock::new(Vec::new());
static EXTRA_GRADIENTS: RwLock<Vec<Arc<Gradient>>> = RwLock::new(Vec::new());
static EXTRA_PATTERNS: RwLock<Vec<Arc<Pattern>>> = RwLock::new(Vec::new());

/// 資料夾裡副檔名為 `extension` 的檔案:(檔名主幹, 內容),依路徑排序。
fn files(dir: Option<&std::path::Path>, extension: &str) -> Vec<(String, Vec<u8>)> {
    let mut paths: Vec<PathBuf> = dir
        .and_then(|d| std::fs::read_dir(d).ok())
        .into_iter()
        .flatten()
        .filter_map(|e| Some(e.ok()?.path()))
        .filter(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case(extension)))
        .collect();
    paths.sort();
    paths.into_iter().filter_map(|p| Some((p.file_stem()?.to_str()?.to_owned(), std::fs::read(&p).ok()?))).collect()
}

pub fn set_extra_dirs(palettes: Option<&std::path::Path>, gradients: Option<&std::path::Path>, patterns: Option<&std::path::Path>) {
    *EXTRA_PALETTES.write().unwrap() = files(palettes, "gpl").into_iter().filter_map(|(name, b)| Palette::parse_gpl(&String::from_utf8_lossy(&b), &name).ok()).map(Arc::new).collect();
    *EXTRA_GRADIENTS.write().unwrap() = files(gradients, "ggr").into_iter().filter_map(|(name, b)| Gradient::parse_ggr(&String::from_utf8_lossy(&b), &name).ok()).map(Arc::new).collect();
    *EXTRA_PATTERNS.write().unwrap() = files(patterns, "pat").into_iter().filter_map(|(_, b)| Pattern::parse_pat(&b).ok()).map(Arc::new).collect();
}
