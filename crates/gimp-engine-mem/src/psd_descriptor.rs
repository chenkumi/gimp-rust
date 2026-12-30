// SPDX-License-Identifier: GPL-3.0-or-later
//! Photoshop ActionDescriptor 的寫出(讀取在 `psd_layerdata.rs`)。圖層樣式與智慧型物件用。
//! 型別代碼依 Adobe 檔案格式規格的 Descriptor structure。

/// 一個 descriptor 值。
pub(crate) enum Desc {
    /// 類別識別字與成員(依序寫出)。
    Obj(&'static str, Vec<(&'static str, Desc)>),
    /// 名稱不是空字串的物件(智慧型濾鏡的 `Fltr`)。
    Named(&'static str, &'static str, Vec<(&'static str, Desc)>),
    List(Vec<Desc>),
    Double(f64),
    /// 單位代碼(`#Pxl`、`#Prc`、`#Ang`、`#Rsl`)與值。
    Unit(&'static str, f64),
    Long(i32),
    Bool(bool),
    Text(String),
    Enum(&'static str, &'static str),
}

/// 4 個字元的識別字寫成「長度 0 + 代碼」;其他寫長度與字串。`warp` 是長度 4 的字串,不是代碼。
fn id(out: &mut Vec<u8>, s: &str) {
    let code = s.len() == 4 && s != "warp";
    out.extend_from_slice(&(if code { 0 } else { s.len() as u32 }).to_be_bytes());
    out.extend_from_slice(s.as_bytes());
}

/// UTF-16,含結尾的 NUL。
pub(crate) fn unicode(out: &mut Vec<u8>, s: &str) {
    let units: Vec<u16> = s.encode_utf16().chain([0]).collect();
    out.extend_from_slice(&(units.len() as u32).to_be_bytes());
    out.extend(units.iter().flat_map(|u| u.to_be_bytes()));
}

fn object(out: &mut Vec<u8>, name: &str, class: &str, items: &[(&str, Desc)]) {
    unicode(out, name);
    id(out, class);
    out.extend_from_slice(&(items.len() as u32).to_be_bytes());
    for (key, v) in items {
        id(out, key);
        value(out, v);
    }
}

fn value(out: &mut Vec<u8>, v: &Desc) {
    match v {
        Desc::Obj(class, items) => {
            out.extend_from_slice(b"Objc");
            object(out, "", class, items);
        }
        Desc::Named(name, class, items) => {
            out.extend_from_slice(b"Objc");
            object(out, name, class, items);
        }
        Desc::List(list) => {
            out.extend_from_slice(b"VlLs");
            out.extend_from_slice(&(list.len() as u32).to_be_bytes());
            list.iter().for_each(|v| value(out, v));
        }
        Desc::Double(v) => {
            out.extend_from_slice(b"doub");
            out.extend_from_slice(&v.to_be_bytes());
        }
        Desc::Unit(unit, v) => {
            out.extend_from_slice(b"UntF");
            out.extend_from_slice(unit.as_bytes());
            out.extend_from_slice(&v.to_be_bytes());
        }
        Desc::Long(v) => {
            out.extend_from_slice(b"long");
            out.extend_from_slice(&v.to_be_bytes());
        }
        Desc::Bool(v) => {
            out.extend_from_slice(b"bool");
            out.push(*v as u8);
        }
        Desc::Text(s) => {
            out.extend_from_slice(b"TEXT");
            unicode(out, s);
        }
        Desc::Enum(kind, v) => {
            out.extend_from_slice(b"enum");
            id(out, kind);
            id(out, v);
        }
    }
}

/// 前綴(區塊自己的版本欄)後面接 descriptor 版本 16 與類別為 `class` 的根物件。
pub(crate) fn block(prefix: &[u8], class: &str, items: &[(&str, Desc)]) -> Vec<u8> {
    let mut out = prefix.to_vec();
    out.extend_from_slice(&16u32.to_be_bytes());
    object(&mut out, "", class, items);
    out
}
