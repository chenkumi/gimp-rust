//! 最省的介面:主程式直接寫進客端記憶體,不經過任何轉換。當作下限。

static mut WINDOW: Vec<f32> = Vec::new();
static mut OUT: Vec<f32> = Vec::new();

/// 配置輸入與輸出緩衝區(長度是 f32 個數),回傳輸入的位址。
#[unsafe(no_mangle)]
pub extern "C" fn buffers(input: u32, output: u32) -> u32 {
    // 單執行緒的客端,每個實例自己一份。
    unsafe {
        let w = &mut *&raw mut WINDOW;
        let o = &mut *&raw mut OUT;
        w.resize(input as usize, 0.0);
        o.resize(output as usize, 0.0);
        w.as_mut_ptr() as u32
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn run(kind: u32, sigma: f32, width: u32, height: u32, left: u32, top: u32, out_width: u32, out_height: u32) -> u32 {
    unsafe {
        let w = &*&raw const WINDOW;
        let o = &mut *&raw mut OUT;
        let job = algo::Job { width: width as usize, height: height as usize, left: left as usize, top: top as usize, out_width: out_width as usize, out_height: out_height as usize };
        algo::run(kind, sigma, algo::pixels(w), job, o.as_chunks_mut().0);
        o.as_ptr() as u32
    }
}
