//! 提議的公開介面(WIT 元件模型):分塊以 `list<f32>` 傳入傳出。

wit_bindgen::generate!({ path: "../wit", world: "filter" });

struct Filter;

impl Guest for Filter {
    fn run(kind: u32, sigma: f32, window: Vec<f32>, width: u32, height: u32, left: u32, top: u32, out_width: u32, out_height: u32) -> Vec<f32> {
        let job = algo::Job { width: width as usize, height: height as usize, left: left as usize, top: top as usize, out_width: out_width as usize, out_height: out_height as usize };
        let mut out = vec![0.0f32; job.out_width * job.out_height * 4];
        algo::run(kind, sigma, algo::pixels(&window), job, out.as_chunks_mut().0);
        out
    }
}

export!(Filter);
