//! 寫 gimp-rust 的 WASM 濾鏡:實作 [`Filter`],再用 [`export_filter!`] 匯出。建置:
//! `cargo build --release --target wasm32-unknown-unknown`(在 `plugins/` 下),把 `.wasm` 放進 `plug-ins` 資料夾。

#[allow(clippy::too_many_arguments)] // 由 WIT 產生
pub mod bindings {
    wit_bindgen::generate!({
        path: "../wit",
        world: "filter",
        pub_export_macro: true,
        export_macro_name: "export_bindings",
        default_bindings_module: "gimp_filter_sdk::bindings",
    });
}

pub use bindings::{Arg, Info, Job, Param, Value};

/// 依名稱取數值參數;沒給就用 `default`。
pub fn number(args: &[Arg], name: &str, default: f64) -> f64 {
    args.iter().find(|a| a.name == name).map_or(default, |a| match a.value {
        Value::Number(v) => v,
        Value::Integer(v) => v as f64,
        Value::Flag(v) => v as i32 as f64,
        Value::Text(_) | Value::Color(_) => default,
    })
}

/// 一個分塊的輸入窗口。
pub struct Window<'a> {
    pub pixels: &'a [[f32; 4]],
    pub job: Job,
}

impl Window<'_> {
    /// 以輸出分塊左上角為原點讀一個像素;超出窗口的位置夾住(窗口的邊就是圖層的邊,或在取樣半徑之外)。
    pub fn get(&self, x: i32, y: i32) -> [f32; 4] {
        let x = (self.job.left as i32 + x).clamp(0, self.job.width as i32 - 1);
        let y = (self.job.top as i32 + y).clamp(0, self.job.height as i32 - 1);
        self.pixels[y as usize * self.job.width as usize + x as usize]
    }
}

pub trait Filter {
    fn describe() -> Info;

    fn margin(_args: &[Arg]) -> u32 {
        0
    }

    fn output_growth(args: &[Arg]) -> [u32; 4] {
        [Self::margin(args); 4]
    }

    /// 算出 `out`(`out_width × out_height`,列優先)。
    fn run(args: &[Arg], window: Window<'_>, out: &mut [[f32; 4]]);
}

#[doc(hidden)]
pub struct Adapter<T>(std::marker::PhantomData<T>);

impl<T: Filter> bindings::Guest for Adapter<T> {
    fn describe() -> Info {
        T::describe()
    }

    fn margin(args: Vec<Arg>) -> u32 {
        T::margin(&args)
    }

    fn output_growth(args: Vec<Arg>) -> (u32, u32, u32, u32) {
        let [l, t, r, b] = T::output_growth(&args);
        (l, t, r, b)
    }

    fn run(args: Vec<Arg>, window: Vec<f32>, job: Job) -> Vec<f32> {
        let mut out = vec![0.0f32; job.out_width as usize * job.out_height as usize * 4];
        T::run(&args, Window { pixels: window.as_chunks().0, job }, out.as_chunks_mut().0);
        out
    }
}

/// 把實作 [`Filter`] 的型別匯出成外掛。
#[macro_export]
macro_rules! export_filter {
    ($filter:ty) => {
        const _: () = {
            type Exported = $crate::Adapter<$filter>;
            $crate::bindings::export_bindings!(Exported with_types_in $crate::bindings);
        };
    };
}
