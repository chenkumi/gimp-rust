//! 濾鏡輸出與 GIMP 比對。每個可當效果的濾鏡各跑預設值與一組非預設值:本專案輸出 PNG,同時把同一個效果存成
//! XCF;GIMP(`filter_compare_gimp.py`)開 XCF、套用效果後匯出 PNG,最後逐像素比較兩張。
//!
//!   cargo run --release -p gimp-engine-mem --example filter_compare -- gen DIR
//!   gimp-3.exe -i --batch-interpreter python-fu-eval --quit -b "import os; os.environ['COMPARE_DIR']=r'DIR'; exec(open(r'filter_compare_gimp.py', encoding='utf-8').read())"
//!   cargo run --release -p gimp-engine-mem --example filter_compare -- diff DIR

use std::path::Path;

use gimp_engine::{Command, Engine, ProcedureCall, Value};
use gimp_engine_mem::MemEngine;

const W: u32 = 256;
const H: u32 = 192;

fn write_input(path: &Path) {
    let mut data = Vec::with_capacity((W * H * 4) as usize);
    let mut seed = 1u32;
    for y in 0..H {
        for x in 0..W {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            let n = (seed >> 24) as u8 / 16;
            // 漸層、色塊、雜訊;右下角半透明,用來看 alpha 的處理。
            let a = if x >= W * 3 / 4 && y >= H / 2 { 128 } else { 255 };
            data.extend_from_slice(&[(x * 240 / W) as u8 + n, (y * 240 / H) as u8 + n, if (x / 32 + y / 32) % 2 == 0 { 40 + n } else { 200 + n }, a]);
        }
    }
    let f = std::io::BufWriter::new(std::fs::File::create(path).unwrap());
    let mut enc = png::Encoder::new(f, W, H);
    enc.set_color(png::ColorType::Rgba);
    enc.write_header().unwrap().write_image_data(&data).unwrap();
}

fn case(dir: &Path, input: &Path, stem: &str, filter: Option<ProcedureCall>) -> Result<(), String> {
    let e = MemEngine::new();
    let run = |c: Command| e.execute(c).map_err(|x| x.to_string());
    let doc = run(Command::OpenDocument { path: input.into() })?.created_docs[0];
    let layer = e.document(doc).map_err(|x| x.to_string())?.layers[0].id;
    if let Some(filter) = filter {
        run(Command::AddEffect { doc, layer, filter, at: None })?;
    }
    run(Command::ExportImage { doc, path: dir.join(format!("{stem}.ours.png")), format: None, options: vec![] })?;
    run(Command::SaveDocument { doc, path: dir.join(format!("{stem}.xcf")) })?;
    Ok(())
}

fn generate(dir: &Path) {
    std::fs::create_dir_all(dir).unwrap();
    let input = dir.join("input.png");
    write_input(&input);
    let report = |stem: &str, r: Result<(), String>| {
        if let Err(m) = r {
            println!("skip {stem}: {m}");
        }
    };
    report("none", case(dir, &input, "none__default", None));
    for p in MemEngine::new().procedures() {
        if !p.effect_capable {
            continue;
        }
        let stem = p.name.replace(':', "_");
        report(&stem, case(dir, &input, &format!("{stem}__default"), Some(ProcedureCall::new(&p.name))));
        let mut tweaked = ProcedureCall::new(&p.name);
        for q in &p.params {
            match (&q.default, q.range) {
                (Some(Value::Float(d)), Some((_, hi))) => tweaked.args.push((q.name.clone(), Value::Float(d + ((hi - d) * 0.1).min(10.0)))),
                (Some(Value::Int(d)), Some((_, hi))) => {
                    let step = (((hi - *d as f64) * 0.1) as i64).clamp(0, 10).max(1);
                    tweaked.args.push((q.name.clone(), Value::Int((d + step).min(hi as i64))));
                }
                _ => {}
            }
        }
        if !tweaked.args.is_empty() {
            report(&stem, case(dir, &input, &format!("{stem}__changed"), Some(tweaked)));
        }
    }
}

fn read(path: &Path) -> Option<(u32, u32, Vec<u8>)> {
    let mut d = png::Decoder::new(std::io::BufReader::new(std::fs::File::open(path).ok()?));
    d.set_transformations(png::Transformations::normalize_to_color8() | png::Transformations::ALPHA);
    let mut r = d.read_info().ok()?;
    let mut buf = vec![0; r.output_buffer_size()];
    let info = r.next_frame(&mut buf).ok()?;
    buf.truncate(info.buffer_size());
    if info.color_type == png::ColorType::GrayscaleAlpha {
        buf = buf.chunks(2).flat_map(|p| [p[0], p[0], p[0], p[1]]).collect();
    }
    Some((info.width, info.height, buf))
}

fn diff(dir: &Path) {
    let mut stems: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .filter_map(|f| f.unwrap().file_name().to_string_lossy().strip_suffix(".ours.png").map(str::to_owned))
        .collect();
    stems.sort();
    println!("{:>4} {:>7} {:>7}  case", "max", "mean", "diff%");
    for stem in stems {
        let (Some(a), Some(b)) = (read(&dir.join(format!("{stem}.ours.png"))), read(&dir.join(format!("{stem}.gimp.png")))) else {
            println!("   -       -       -  {stem} (no GIMP output)");
            continue;
        };
        if (a.0, a.1) != (b.0, b.1) {
            println!("   -       -       -  {stem} (size {}x{} vs {}x{})", a.0, a.1, b.0, b.1);
            continue;
        }
        let (mut max, mut sum, mut differing) = (0u8, 0u64, 0u64);
        for (p, q) in a.2.chunks(4).zip(b.2.chunks(4)) {
            // 完全透明的像素顏色看不到,不比。
            if p[3] == 0 && q[3] == 0 {
                continue;
            }
            // 顏色比預乘後的值:半透明處攤平時顏色由預乘 8 位元還原,低 alpha 的幾階差異只是量化。
            let pm = |v: u8, a: u8| ((u32::from(v) * u32::from(a) + 127) / 255) as u8;
            let d = (0..3).map(|i| pm(p[i], p[3]).abs_diff(pm(q[i], q[3]))).max().unwrap().max(p[3].abs_diff(q[3]));
            max = max.max(d);
            sum += d as u64;
            differing += (d > 1) as u64;
        }
        let n = (a.0 * a.1) as f64;
        println!("{max:>4} {:>7.2} {:>6.1}%  {stem}", sum as f64 / n, differing as f64 * 100.0 / n);
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        ["gen", dir] => generate(Path::new(dir)),
        ["diff", dir] => diff(Path::new(dir)),
        _ => eprintln!("usage: filter_compare gen|diff DIR"),
    }
}
