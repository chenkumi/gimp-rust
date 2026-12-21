//! GEGL 的 NoHalo 與 LoHalo 取樣器。
//!
//! 移植自(LGPL-3.0-or-later,GEGL):`gegl/buffer/gegl-sampler-nohalo.c`(`nohalo_subdivision`、`lbb`、`teepee`、
//! `gegl_sampler_nohalo_get`)與 `gegl-sampler-lohalo.c`(`sigmoidal` 系列、`robidoux`、`gegl_sampler_lohalo_get`)。
//! 運算用單精度(`gfloat`)與原始碼相同的順序,橢圓幾何用雙精度。
//!
//! 座標是像素邊角座標(像素 i 的中心在 i + ½),`get(ix, iy)` 回傳該像素預乘的 RGBA(來源之外由呼叫端決定,
//! 也就是 abyss)。`jinv` 是 `[a, b, c, d]` = GEGL 的 `scale->coeff`(目的到來源的反 Jacobian,列優先);
//! `None` 等於單位矩陣(不縮小)。縮小時兩者都與 EWA(NoHalo 用帳篷核、LoHalo 用 Robidoux 三次核)混合。
//!
//! 未對齊:GEGL 的取樣視窗是 27×27(`OFFSET_0` = 13),這裡直接向 `get` 要像素,視窗外不特別截斷以外的處理
//! 只有 EWA 的範圍限制在 ±13 內(與 GEGL 相同)。

const OFFSET_0: i32 = 13;

type Px = [f32; 4];

#[inline]
fn minmod(a: f32, b: f32, aa: f32, ab: f32) -> f32 {
    if ab >= 0.0 {
        if aa <= ab { a } else { b }
    } else {
        0.0
    }
}

#[inline]
fn fmin(x: f32, y: f32) -> f32 {
    if x <= y { x } else { y }
}
#[inline]
fn fmax(x: f32, y: f32) -> f32 {
    if x >= y { x } else { y }
}
#[inline]
fn fabs(x: f32) -> f32 {
    if x >= 0.0 { x } else { -x }
}
#[inline]
fn sign(x: f32) -> f32 {
    if x >= 0.0 { 1.0 } else { -1.0 }
}

/// `nohalo_subdivision`:`v[r][c]`,r = uno…cin(0…4)、c = one…fiv(0…4);回傳 LBB 的 4×4 模板(列 uno…qua、行 one…fou)。
#[allow(clippy::excessive_precision)]
fn nohalo_subdivision(v: &[[f32; 5]; 5]) -> [[f32; 4]; 4] {
    let (uno_two, uno_thr, uno_fou) = (v[0][1], v[0][2], v[0][3]);
    let (dos_one, dos_two, dos_thr, dos_fou, dos_fiv) = (v[1][0], v[1][1], v[1][2], v[1][3], v[1][4]);
    let (tre_one, tre_two, tre_thr, tre_fou, tre_fiv) = (v[2][0], v[2][1], v[2][2], v[2][3], v[2][4]);
    let (qua_one, qua_two, qua_thr, qua_fou, qua_fiv) = (v[3][0], v[3][1], v[3][2], v[3][3], v[3][4]);
    let (cin_two, cin_thr, cin_fou) = (v[4][1], v[4][2], v[4][3]);

    let d_unodos_two = dos_two - uno_two;
    let d_dostre_two = tre_two - dos_two;
    let d_trequa_two = qua_two - tre_two;
    let d_quacin_two = cin_two - qua_two;
    let d_unodos_thr = dos_thr - uno_thr;
    let d_dostre_thr = tre_thr - dos_thr;
    let d_trequa_thr = qua_thr - tre_thr;
    let d_quacin_thr = cin_thr - qua_thr;
    let d_unodos_fou = dos_fou - uno_fou;
    let d_dostre_fou = tre_fou - dos_fou;
    let d_trequa_fou = qua_fou - tre_fou;
    let d_quacin_fou = cin_fou - qua_fou;
    let d_dos_onetwo = dos_two - dos_one;
    let d_dos_twothr = dos_thr - dos_two;
    let d_dos_thrfou = dos_fou - dos_thr;
    let d_dos_foufiv = dos_fiv - dos_fou;
    let d_tre_onetwo = tre_two - tre_one;
    let d_tre_twothr = tre_thr - tre_two;
    let d_tre_thrfou = tre_fou - tre_thr;
    let d_tre_foufiv = tre_fiv - tre_fou;
    let d_qua_onetwo = qua_two - qua_one;
    let d_qua_twothr = qua_thr - qua_two;
    let d_qua_thrfou = qua_fou - qua_thr;
    let d_qua_foufiv = qua_fiv - qua_fou;

    let d_unodos_times_dostre_two = d_unodos_two * d_dostre_two;
    let d_dostre_two_sq = d_dostre_two * d_dostre_two;
    let d_dostre_times_trequa_two = d_dostre_two * d_trequa_two;
    let d_trequa_times_quacin_two = d_quacin_two * d_trequa_two;
    let d_quacin_two_sq = d_quacin_two * d_quacin_two;

    let d_unodos_times_dostre_thr = d_unodos_thr * d_dostre_thr;
    let d_dostre_thr_sq = d_dostre_thr * d_dostre_thr;
    let d_dostre_times_trequa_thr = d_trequa_thr * d_dostre_thr;
    let d_trequa_times_quacin_thr = d_trequa_thr * d_quacin_thr;
    let d_quacin_thr_sq = d_quacin_thr * d_quacin_thr;

    let d_unodos_times_dostre_fou = d_unodos_fou * d_dostre_fou;
    let d_dostre_fou_sq = d_dostre_fou * d_dostre_fou;
    let d_dostre_times_trequa_fou = d_trequa_fou * d_dostre_fou;
    let d_trequa_times_quacin_fou = d_trequa_fou * d_quacin_fou;
    let d_quacin_fou_sq = d_quacin_fou * d_quacin_fou;

    let d_dos_onetwo_times_twothr = d_dos_onetwo * d_dos_twothr;
    let d_dos_twothr_sq = d_dos_twothr * d_dos_twothr;
    let d_dos_twothr_times_thrfou = d_dos_twothr * d_dos_thrfou;
    let d_dos_thrfou_times_foufiv = d_dos_thrfou * d_dos_foufiv;
    let d_dos_foufiv_sq = d_dos_foufiv * d_dos_foufiv;

    let d_tre_onetwo_times_twothr = d_tre_onetwo * d_tre_twothr;
    let d_tre_twothr_sq = d_tre_twothr * d_tre_twothr;
    let d_tre_twothr_times_thrfou = d_tre_thrfou * d_tre_twothr;
    let d_tre_thrfou_times_foufiv = d_tre_thrfou * d_tre_foufiv;
    let d_tre_foufiv_sq = d_tre_foufiv * d_tre_foufiv;

    let d_qua_onetwo_times_twothr = d_qua_onetwo * d_qua_twothr;
    let d_qua_twothr_sq = d_qua_twothr * d_qua_twothr;
    let d_qua_twothr_times_thrfou = d_qua_thrfou * d_qua_twothr;
    let d_qua_thrfou_times_foufiv = d_qua_thrfou * d_qua_foufiv;
    let d_qua_foufiv_sq = d_qua_foufiv * d_qua_foufiv;

    let dos_thr_y = minmod(d_dostre_thr, d_unodos_thr, d_dostre_thr_sq, d_unodos_times_dostre_thr);
    let tre_thr_y = minmod(d_dostre_thr, d_trequa_thr, d_dostre_thr_sq, d_dostre_times_trequa_thr);
    let newval_uno_two = 0.5 * (dos_thr + tre_thr + 0.5 * (dos_thr_y - tre_thr_y));

    let qua_thr_y = minmod(d_quacin_thr, d_trequa_thr, d_quacin_thr_sq, d_trequa_times_quacin_thr);
    let newval_tre_two = 0.5 * (tre_thr + qua_thr + 0.5 * (tre_thr_y - qua_thr_y));

    let tre_fou_y = minmod(d_dostre_fou, d_trequa_fou, d_dostre_fou_sq, d_dostre_times_trequa_fou);
    let qua_fou_y = minmod(d_quacin_fou, d_trequa_fou, d_quacin_fou_sq, d_trequa_times_quacin_fou);
    let newval_tre_fou = 0.5 * (tre_fou + qua_fou + 0.5 * (tre_fou_y - qua_fou_y));

    let dos_fou_y = minmod(d_dostre_fou, d_unodos_fou, d_dostre_fou_sq, d_unodos_times_dostre_fou);
    let newval_uno_fou = 0.5 * (dos_fou + tre_fou + 0.5 * (dos_fou_y - tre_fou_y));

    let tre_two_x = minmod(d_tre_twothr, d_tre_onetwo, d_tre_twothr_sq, d_tre_onetwo_times_twothr);
    let tre_thr_x = minmod(d_tre_twothr, d_tre_thrfou, d_tre_twothr_sq, d_tre_twothr_times_thrfou);
    let newval_dos_one = 0.5 * (tre_two + tre_thr + 0.5 * (tre_two_x - tre_thr_x));

    let tre_fou_x = minmod(d_tre_foufiv, d_tre_thrfou, d_tre_foufiv_sq, d_tre_thrfou_times_foufiv);
    let tre_thr_x_minus_tre_fou_x = tre_thr_x - tre_fou_x;
    let newval_dos_thr = 0.5 * (tre_thr + tre_fou + 0.5 * tre_thr_x_minus_tre_fou_x);

    let qua_thr_x = minmod(d_qua_twothr, d_qua_thrfou, d_qua_twothr_sq, d_qua_twothr_times_thrfou);
    let qua_fou_x = minmod(d_qua_foufiv, d_qua_thrfou, d_qua_foufiv_sq, d_qua_thrfou_times_foufiv);
    let qua_thr_x_minus_qua_fou_x = qua_thr_x - qua_fou_x;
    let newval_qua_thr = 0.5 * (qua_thr + qua_fou + 0.5 * qua_thr_x_minus_qua_fou_x);

    let qua_two_x = minmod(d_qua_twothr, d_qua_onetwo, d_qua_twothr_sq, d_qua_onetwo_times_twothr);
    let newval_qua_one = 0.5 * (qua_two + qua_thr + 0.5 * (qua_two_x - qua_thr_x));

    let newval_tre_thr = 0.5 * (newval_tre_two + newval_tre_fou + 0.25 * (tre_thr_x_minus_tre_fou_x + qua_thr_x_minus_qua_fou_x));

    let dos_thr_x = minmod(d_dos_twothr, d_dos_thrfou, d_dos_twothr_sq, d_dos_twothr_times_thrfou);
    let dos_fou_x = minmod(d_dos_foufiv, d_dos_thrfou, d_dos_foufiv_sq, d_dos_thrfou_times_foufiv);
    let newval_uno_thr =
        0.5 * (newval_uno_two + newval_dos_thr + 0.5 * (dos_fou - tre_thr + 0.5 * (dos_fou_y - tre_fou_y + dos_thr_x - dos_fou_x)));

    let tre_two_y = minmod(d_dostre_two, d_trequa_two, d_dostre_two_sq, d_dostre_times_trequa_two);
    let qua_two_y = minmod(d_quacin_two, d_trequa_two, d_quacin_two_sq, d_trequa_times_quacin_two);
    let newval_tre_one =
        0.5 * (newval_dos_one + newval_tre_two + 0.5 * (qua_two - tre_thr + 0.5 * (qua_two_x - qua_thr_x + tre_two_y - qua_two_y)));

    let dos_two_x = minmod(d_dos_twothr, d_dos_onetwo, d_dos_twothr_sq, d_dos_onetwo_times_twothr);
    let dos_two_y = minmod(d_dostre_two, d_unodos_two, d_dostre_two_sq, d_unodos_times_dostre_two);
    let newval_uno_one = 0.25
        * (dos_two + dos_thr + tre_two + tre_thr
            + 0.5 * (dos_two_x - dos_thr_x + tre_two_x - tre_thr_x + dos_two_y + dos_thr_y - tre_two_y - tre_thr_y));

    [
        [newval_uno_one, newval_uno_two, newval_uno_thr, newval_uno_fou],
        [newval_dos_one, tre_thr, newval_dos_thr, tre_fou],
        [newval_tre_one, newval_tre_two, newval_tre_thr, newval_tre_fou],
        [newval_qua_one, qua_thr, newval_qua_thr, qua_fou],
    ]
}

/// `lbb`:`w` 是 16 個係數(`c00 c10 c01 c11`、`dx`、`dy`、`dxdy` 各四個),`g` 是 4×4 模板。
fn lbb(w: &[[f32; 4]; 4], g: &[[f32; 4]; 4]) -> f32 {
    let [c00, c10, c01, c11] = w[0];
    let [c00dx, c10dx, c01dx, c11dx] = w[1];
    let [c00dy, c10dy, c01dy, c11dy] = w[2];
    let [c00dxdy, c10dxdy, c01dxdy, c11dxdy] = w[3];
    let [uno_one, uno_two, uno_thr, uno_fou] = g[0];
    let [dos_one, dos_two, dos_thr, dos_fou] = g[1];
    let [tre_one, tre_two, tre_thr, tre_fou] = g[2];
    let [qua_one, qua_two, qua_thr, qua_fou] = g[3];

    let m1 = if dos_two <= dos_thr { dos_two } else { dos_thr };
    let mm1 = if dos_two <= dos_thr { dos_thr } else { dos_two };
    let m2 = if tre_two <= tre_thr { tre_two } else { tre_thr };
    let mm2 = if tre_two <= tre_thr { tre_thr } else { tre_two };
    let m4 = if qua_two <= qua_thr { qua_two } else { qua_thr };
    let mm4 = if qua_two <= qua_thr { qua_thr } else { qua_two };
    let m3 = if uno_two <= uno_thr { uno_two } else { uno_thr };
    let mm3 = if uno_two <= uno_thr { uno_thr } else { uno_two };
    let m5 = fmin(m1, m2);
    let mm5 = fmax(mm1, mm2);
    let m6 = if dos_one <= tre_one { dos_one } else { tre_one };
    let mm6 = if dos_one <= tre_one { tre_one } else { dos_one };
    let m7 = if dos_fou <= tre_fou { dos_fou } else { tre_fou };
    let mm7 = if dos_fou <= tre_fou { tre_fou } else { dos_fou };
    let m13 = if dos_fou <= qua_fou { dos_fou } else { qua_fou };
    let mm13 = if dos_fou <= qua_fou { qua_fou } else { dos_fou };
    let m9 = fmin(m5, m4);
    let mm9 = fmax(mm5, mm4);
    let m11 = fmin(m6, qua_one);
    let mm11 = fmax(mm6, qua_one);
    let m10 = fmin(m6, uno_one);
    let mm10 = fmax(mm6, uno_one);
    let m8 = fmin(m5, m3);
    let mm8 = fmax(mm5, mm3);
    let m12 = fmin(m7, uno_fou);
    let mm12 = fmax(mm7, uno_fou);
    let min11 = fmin(m9, m13);
    let max11 = fmax(mm9, mm13);
    let min01 = fmin(m9, m11);
    let max01 = fmax(mm9, mm11);
    let min00 = fmin(m8, m10);
    let max00 = fmax(mm8, mm10);
    let min10 = fmin(m8, m12);
    let max10 = fmax(mm8, mm12);

    let u11 = tre_thr - min11;
    let v11 = max11 - tre_thr;
    let u01 = tre_two - min01;
    let v01 = max01 - tre_two;
    let u00 = dos_two - min00;
    let v00 = max00 - dos_two;
    let u10 = dos_thr - min10;
    let v10 = max10 - dos_thr;

    let dble_dzdx00i = dos_thr - dos_one;
    let dble_dzdy11i = qua_thr - dos_thr;
    let dble_dzdx10i = dos_fou - dos_two;
    let dble_dzdy01i = qua_two - dos_two;
    let dble_dzdx01i = tre_thr - tre_one;
    let dble_dzdy10i = tre_thr - uno_thr;
    let dble_dzdx11i = tre_fou - tre_two;
    let dble_dzdy00i = tre_two - uno_two;

    let sign_dzdx00 = sign(dble_dzdx00i);
    let sign_dzdx10 = sign(dble_dzdx10i);
    let sign_dzdx01 = sign(dble_dzdx01i);
    let sign_dzdx11 = sign(dble_dzdx11i);
    let sign_dzdy00 = sign(dble_dzdy00i);
    let sign_dzdy10 = sign(dble_dzdy10i);
    let sign_dzdy01 = sign(dble_dzdy01i);
    let sign_dzdy11 = sign(dble_dzdy11i);

    let quad_d2zdxdy00i = uno_one - uno_thr + dble_dzdx01i;
    let quad_d2zdxdy10i = uno_two - uno_fou + dble_dzdx11i;
    let quad_d2zdxdy01i = qua_thr - qua_one - dble_dzdx00i;
    let quad_d2zdxdy11i = qua_fou - qua_two - dble_dzdx10i;

    let dble_slopelimit_00 = 6.0 * fmin(u00, v00);
    let dble_slopelimit_10 = 6.0 * fmin(u10, v10);
    let dble_slopelimit_01 = 6.0 * fmin(u01, v01);
    let dble_slopelimit_11 = 6.0 * fmin(u11, v11);

    let clamp = |s: f32, i: f32, limit: f32| if s * i <= limit { i } else { s * limit };
    let dble_dzdx00 = clamp(sign_dzdx00, dble_dzdx00i, dble_slopelimit_00);
    let dble_dzdy00 = clamp(sign_dzdy00, dble_dzdy00i, dble_slopelimit_00);
    let dble_dzdx10 = clamp(sign_dzdx10, dble_dzdx10i, dble_slopelimit_10);
    let dble_dzdy10 = clamp(sign_dzdy10, dble_dzdy10i, dble_slopelimit_10);
    let dble_dzdx01 = clamp(sign_dzdx01, dble_dzdx01i, dble_slopelimit_01);
    let dble_dzdy01 = clamp(sign_dzdy01, dble_dzdy01i, dble_slopelimit_01);
    let dble_dzdx11 = clamp(sign_dzdx11, dble_dzdx11i, dble_slopelimit_11);
    let dble_dzdy11 = clamp(sign_dzdy11, dble_dzdy11i, dble_slopelimit_11);

    let twelve_sum00 = 6.0 * (dble_dzdx00 + dble_dzdy00);
    let twelve_dif00 = 6.0 * (dble_dzdx00 - dble_dzdy00);
    let twelve_sum10 = 6.0 * (dble_dzdx10 + dble_dzdy10);
    let twelve_dif10 = 6.0 * (dble_dzdx10 - dble_dzdy10);
    let twelve_sum01 = 6.0 * (dble_dzdx01 + dble_dzdy01);
    let twelve_dif01 = 6.0 * (dble_dzdx01 - dble_dzdy01);
    let twelve_sum11 = 6.0 * (dble_dzdx11 + dble_dzdy11);
    let twelve_dif11 = 6.0 * (dble_dzdx11 - dble_dzdy11);

    let twelve_abs_sum00 = fabs(twelve_sum00);
    let twelve_abs_sum10 = fabs(twelve_sum10);
    let twelve_abs_sum01 = fabs(twelve_sum01);
    let twelve_abs_sum11 = fabs(twelve_sum11);

    let u00_times_36 = 36.0 * u00;
    let u10_times_36 = 36.0 * u10;
    let u01_times_36 = 36.0 * u01;
    let u11_times_36 = 36.0 * u11;

    let quad_d2zdxdy00ii = fmax(quad_d2zdxdy00i, twelve_abs_sum00 - u00_times_36);
    let quad_d2zdxdy10ii = fmax(quad_d2zdxdy10i, twelve_abs_sum10 - u10_times_36);
    let quad_d2zdxdy01ii = fmax(quad_d2zdxdy01i, twelve_abs_sum01 - u01_times_36);
    let quad_d2zdxdy11ii = fmax(quad_d2zdxdy11i, twelve_abs_sum11 - u11_times_36);

    let v00_times_36 = 36.0 * v00;
    let v10_times_36 = 36.0 * v10;
    let v01_times_36 = 36.0 * v01;
    let v11_times_36 = 36.0 * v11;

    let quad_d2zdxdy00iii = fmin(quad_d2zdxdy00ii, v00_times_36 - twelve_abs_sum00);
    let quad_d2zdxdy10iii = fmin(quad_d2zdxdy10ii, v10_times_36 - twelve_abs_sum10);
    let quad_d2zdxdy01iii = fmin(quad_d2zdxdy01ii, v01_times_36 - twelve_abs_sum01);
    let quad_d2zdxdy11iii = fmin(quad_d2zdxdy11ii, v11_times_36 - twelve_abs_sum11);

    let twelve_abs_dif00 = fabs(twelve_dif00);
    let twelve_abs_dif10 = fabs(twelve_dif10);
    let twelve_abs_dif01 = fabs(twelve_dif01);
    let twelve_abs_dif11 = fabs(twelve_dif11);

    let quad_d2zdxdy00iiii = fmax(quad_d2zdxdy00iii, twelve_abs_dif00 - v00_times_36);
    let quad_d2zdxdy10iiii = fmax(quad_d2zdxdy10iii, twelve_abs_dif10 - v10_times_36);
    let quad_d2zdxdy01iiii = fmax(quad_d2zdxdy01iii, twelve_abs_dif01 - v01_times_36);
    let quad_d2zdxdy11iiii = fmax(quad_d2zdxdy11iii, twelve_abs_dif11 - v11_times_36);

    let quad_d2zdxdy00 = fmin(quad_d2zdxdy00iiii, u00_times_36 - twelve_abs_dif00);
    let quad_d2zdxdy10 = fmin(quad_d2zdxdy10iiii, u10_times_36 - twelve_abs_dif10);
    let quad_d2zdxdy01 = fmin(quad_d2zdxdy01iiii, u01_times_36 - twelve_abs_dif01);
    let quad_d2zdxdy11 = fmin(quad_d2zdxdy11iiii, u11_times_36 - twelve_abs_dif11);

    let newval1 = c00 * dos_two + c10 * dos_thr + c01 * tre_two + c11 * tre_thr;
    let newval2 = c00dx * dble_dzdx00
        + c10dx * dble_dzdx10
        + c01dx * dble_dzdx01
        + c11dx * dble_dzdx11
        + c00dy * dble_dzdy00
        + c10dy * dble_dzdy10
        + c01dy * dble_dzdy01
        + c11dy * dble_dzdy11;
    let newval3 = c00dxdy * quad_d2zdxdy00 + c10dxdy * quad_d2zdxdy10 + c01dxdy * quad_d2zdxdy01 + c11dxdy * quad_d2zdxdy11;
    newval1 + 0.5 * (newval2 + 0.5 * newval3)
}

/// 反 Jacobian 的 EWA 橢圓(兩個取樣器共用,`ClampUpAxes`)。縮小程度不到 1(`twice_s1s1 <= 2`)時回傳 `None`。
struct Ellipse {
    c_major: (f32, f32),
    c_minor: (f32, f32),
    half_width: f32,
    half_height: f32,
    theta: f32,
}

fn ellipse(jinv: Option<[f64; 4]>, radius: f32) -> Option<Ellipse> {
    let [a, b, c, d] = jinv.unwrap_or([1.0, 0.0, 0.0, 1.0]);
    let (aa, bb, cc, dd) = (a * a, b * b, c * c, d * d);
    let n11 = aa + bb;
    let n12 = a * c + b * d;
    let n21 = n12;
    let n22 = cc + dd;
    let det = a * d - b * c;
    let twice_det = det + det;
    let frobenius_squared = n11 + n22;
    let discriminant = (frobenius_squared + twice_det) * (frobenius_squared - twice_det);
    let sqrt_discriminant = if discriminant > 0.0 { discriminant.sqrt() } else { 0.0 };
    let twice_s1s1 = frobenius_squared + sqrt_discriminant;
    if twice_s1s1 <= 2.0 {
        return None;
    }
    let s1s1 = 0.5 * twice_s1s1;
    let s2s2 = 0.5 * (frobenius_squared - sqrt_discriminant);
    let s1s1minusn11 = s1s1 - n11;
    let s1s1minusn22 = s1s1 - n22;
    let (sq11, sq22) = (s1s1minusn11 * s1s1minusn11, s1s1minusn22 * s1s1minusn22);
    let temp_u11 = if sq11 >= sq22 { n12 } else { s1s1minusn22 };
    let temp_u21 = if sq11 >= sq22 { s1s1minusn11 } else { n21 };
    let norm = (temp_u11 * temp_u11 + temp_u21 * temp_u21).sqrt();
    let u11 = if norm > 0.0 { temp_u11 / norm } else { 1.0 };
    let u21 = if norm > 0.0 { temp_u21 / norm } else { 0.0 };
    let major_mag = if s1s1 <= 1.0 { 1.0 } else { s1s1.sqrt() };
    let minor_mag = if s2s2 <= 1.0 { 1.0 } else { s2s2.sqrt() };
    let (major_unit_x, major_unit_y) = (u11, u21);
    let (minor_unit_x, minor_unit_y) = (-u21, u11);
    let c_major = ((major_unit_x / major_mag) as f32, (major_unit_y / major_mag) as f32);
    let c_minor = ((minor_unit_x / minor_mag) as f32, (minor_unit_y / minor_mag) as f32);
    let (major_x, major_y) = (major_mag * major_unit_x, major_mag * major_unit_y);
    let (minor_x, minor_y) = (minor_mag * minor_unit_x, minor_mag * minor_unit_y);
    let ellipse_a = major_y * major_y + minor_y * minor_y;
    let folded_ellipse_b = major_x * major_y + minor_x * minor_y;
    let ellipse_c = major_x * major_x + minor_x * minor_x;
    let ellipse_f = major_mag * minor_mag;
    let bounding_box_factor = ellipse_f * ellipse_f / (ellipse_c * ellipse_a - folded_ellipse_b * folded_ellipse_b);
    let half_width = radius * ((ellipse_c * bounding_box_factor) as f32).sqrt();
    let half_height = radius * ((ellipse_a * bounding_box_factor) as f32).sqrt();
    Some(Ellipse { c_major, c_minor, half_width, half_height, theta: (1.0 / ellipse_f) as f32 })
}

/// EWA 加權平均的分子與權重和(`ewa_update` 迴圈)。
fn ewa(e: &Ellipse, x_0: f32, y_0: f32, ix: i32, iy: i32, get: &dyn Fn(i32, i32) -> Px, kernel: fn(f32, f32, f32, f32, f32, f32) -> f32) -> ([f32; 4], f64) {
    let left = ((x_0 - e.half_width).ceil() as i32).max(-OFFSET_0);
    let rite = ((x_0 + e.half_width).floor() as i32).min(OFFSET_0);
    let top = ((y_0 - e.half_height).ceil() as i32).max(-OFFSET_0);
    let bot = ((y_0 + e.half_height).floor() as i32).min(OFFSET_0);
    let (mut total, mut sum) = (0.0f64, [0.0f32; 4]);
    let mut i = top;
    // GEGL 用 do-while:範圍是空的時候仍然執行一次。
    loop {
        let mut j = left;
        loop {
            let w = kernel(e.c_major.0, e.c_major.1, e.c_minor.0, e.c_minor.1, x_0 - j as f32, y_0 - i as f32);
            total += w as f64;
            let p = get(ix + j, iy + i);
            for c in 0..4 {
                sum[c] += w * p[c];
            }
            j += 1;
            if j > rite {
                break;
            }
        }
        i += 1;
        if i > bot {
            break;
        }
    }
    (sum, total)
}

fn teepee(c_major_x: f32, c_major_y: f32, c_minor_x: f32, c_minor_y: f32, s: f32, t: f32) -> f32 {
    let q1 = s * c_major_x + t * c_major_y;
    let q2 = s * c_minor_x + t * c_minor_y;
    let r2 = q1 * q1 + q2 * q2;
    if r2 < 1.0 { 1.0 - r2.sqrt() } else { 0.0 }
}

/// 錨點像素與相對位置(`ix_0`、`x_0`):取最近的像素中心。
fn anchor(x: f64, y: f64) -> (i32, i32, f32, f32) {
    let (ix, iy) = (x.floor() as i32, y.floor() as i32);
    let (x_0, y_0) = ((x - 0.5 - ix as f64) as f32, (y - 0.5 - iy as f64) as f32);
    (ix, iy, x_0, y_0)
}

/// NoHalo(`gegl_sampler_nohalo_get`)。
pub fn nohalo(get: &dyn Fn(i32, i32) -> Px, x: f64, y: f64, jinv: Option<[f64; 4]>) -> Px {
    let (ix_0, iy_0, x_0, y_0) = anchor(x, y);
    let sx: i32 = if x_0 >= 0.0 { 1 } else { -1 };
    let sy: i32 = if y_0 >= 0.0 { 1 } else { -1 };
    let (fsx, fsy) = (sx as f32, sy as f32);

    // 以最近像素為中心,往取樣點的反方向反射模板(程式裡的 `shift_back` 是 −符號)。
    let xp1over2 = (2.0 * fsx) * x_0;
    let xm1over2 = xp1over2 + -1.0;
    let onepx = 0.5 + xp1over2;
    let onemx = 1.5 - xp1over2;
    let xp1over2sq = xp1over2 * xp1over2;
    let yp1over2 = (2.0 * fsy) * y_0;
    let ym1over2 = yp1over2 + -1.0;
    let onepy = 0.5 + yp1over2;
    let onemy = 1.5 - yp1over2;
    let yp1over2sq = yp1over2 * yp1over2;
    let xm1over2sq = xm1over2 * xm1over2;
    let ym1over2sq = ym1over2 * ym1over2;
    let twice1px = onepx + onepx;
    let twice1py = onepy + onepy;
    let twice1mx = onemx + onemx;
    let twice1my = onemy + onemy;
    let xm1over2sq_times_ym1over2sq = xm1over2sq * ym1over2sq;
    let xp1over2sq_times_ym1over2sq = xp1over2sq * ym1over2sq;
    let xp1over2sq_times_yp1over2sq = xp1over2sq * yp1over2sq;
    let xm1over2sq_times_yp1over2sq = xm1over2sq * yp1over2sq;
    let four_times_1px_times_1py = twice1px * twice1py;
    let four_times_1mx_times_1py = twice1mx * twice1py;
    let twice_xp1over2_times_1py = xp1over2 * twice1py;
    let twice_xm1over2_times_1py = xm1over2 * twice1py;
    let twice_xm1over2_times_1my = xm1over2 * twice1my;
    let twice_xp1over2_times_1my = xp1over2 * twice1my;
    let four_times_1mx_times_1my = twice1mx * twice1my;
    let four_times_1px_times_1my = twice1px * twice1my;
    let twice_1px_times_ym1over2 = twice1px * ym1over2;
    let twice_1mx_times_ym1over2 = twice1mx * ym1over2;
    let xp1over2_times_ym1over2 = xp1over2 * ym1over2;
    let xm1over2_times_ym1over2 = xm1over2 * ym1over2;
    let xm1over2_times_yp1over2 = xm1over2 * yp1over2;
    let xp1over2_times_yp1over2 = xp1over2 * yp1over2;
    let twice_1mx_times_yp1over2 = twice1mx * yp1over2;
    let twice_1px_times_yp1over2 = twice1px * yp1over2;

    let c00 = four_times_1px_times_1py * xm1over2sq_times_ym1over2sq;
    let c00dx = twice_xp1over2_times_1py * xm1over2sq_times_ym1over2sq;
    let c00dy = twice_1px_times_yp1over2 * xm1over2sq_times_ym1over2sq;
    let c00dxdy = xp1over2_times_yp1over2 * xm1over2sq_times_ym1over2sq;
    let c10 = four_times_1mx_times_1py * xp1over2sq_times_ym1over2sq;
    let c10dx = twice_xm1over2_times_1py * xp1over2sq_times_ym1over2sq;
    let c10dy = twice_1mx_times_yp1over2 * xp1over2sq_times_ym1over2sq;
    let c10dxdy = xm1over2_times_yp1over2 * xp1over2sq_times_ym1over2sq;
    let c01 = four_times_1px_times_1my * xm1over2sq_times_yp1over2sq;
    let c01dx = twice_xp1over2_times_1my * xm1over2sq_times_yp1over2sq;
    let c01dy = twice_1px_times_ym1over2 * xm1over2sq_times_yp1over2sq;
    let c01dxdy = xp1over2_times_ym1over2 * xm1over2sq_times_yp1over2sq;
    let c11 = four_times_1mx_times_1my * xp1over2sq_times_yp1over2sq;
    let c11dx = twice_xm1over2_times_1my * xp1over2sq_times_yp1over2sq;
    let c11dy = twice_1mx_times_ym1over2 * xp1over2sq_times_yp1over2sq;
    let c11dxdy = xm1over2_times_ym1over2 * xp1over2sq_times_yp1over2sq;
    let w = [[c00, c10, c01, c11], [c00dx, c10dx, c01dx, c11dx], [c00dy, c10dy, c01dy, c11dy], [c00dxdy, c10dxdy, c01dxdy, c11dxdy]];

    // 列:uno = −2、dos = −1、tre = 0、qua = +1、cin = +2;行:one = −2 … fiv = +2(都乘上符號)。
    let mut grid = [[[0.0f32; 4]; 5]; 5];
    for (r, row) in grid.iter_mut().enumerate() {
        for (c, cell) in row.iter_mut().enumerate() {
            // 模板四個角落沒用到(uno 與 cin 只有 two…fou)。
            if (r == 0 || r == 4) && (c == 0 || c == 4) {
                continue;
            }
            *cell = get(ix_0 + sx * (c as i32 - 2), iy_0 + sy * (r as i32 - 2));
        }
    }
    let mut out = [0.0f32; 4];
    for ch in 0..4 {
        let v: [[f32; 5]; 5] = std::array::from_fn(|r| std::array::from_fn(|c| grid[r][c][ch]));
        out[ch] = lbb(&w, &nohalo_subdivision(&v));
    }

    if let Some(e) = ellipse(jinv, 1.0) {
        let (sum, total) = ewa(&e, x_0, y_0, ix_0, iy_0, get, teepee);
        let beta = ((1.0 - e.theta as f64) / total) as f32;
        for c in 0..4 {
            out[c] = e.theta * out[c] + beta * sum[c];
        }
    }
    out
}

const LOHALO_CONTRAST: f64 = 3.38589;

fn sigmoidal(p: f64) -> f64 {
    (0.5 * LOHALO_CONTRAST * (p - 0.5)).tanh()
}

fn sigmoidalf(p: f32) -> f32 {
    ((0.5 * LOHALO_CONTRAST) as f32 * p + (-0.25 * LOHALO_CONTRAST) as f32).tanh()
}

fn extended_sigmoidal(q: f32) -> f32 {
    let sig1 = sigmoidal(1.0);
    let slope = (1.0 / sig1 - sig1) * 0.25 * LOHALO_CONTRAST;
    let slope_times_q = slope as f32 * q;
    if q <= 0.0 {
        return slope_times_q;
    }
    if q >= 1.0 {
        return slope_times_q + (1.0 - slope) as f32;
    }
    (0.5 / sig1) as f32 * sigmoidalf(q) + 0.5
}

fn inverse_sigmoidal(p: f32) -> f32 {
    let sig1 = sigmoidal(1.0);
    let sig0 = -sig1;
    let slope = (1.0 / sig1 + sig0) * 0.25 * LOHALO_CONTRAST;
    let one_over_slope = 1.0 / slope;
    let p_over_slope = p * one_over_slope as f32;
    if p <= 0.0 {
        return p_over_slope;
    }
    if p >= 1.0 {
        return p_over_slope + (1.0 - one_over_slope) as f32;
    }
    let ssq = (2.0 * sig1) as f32 * p + sig0 as f32;
    (2.0 / LOHALO_CONTRAST) as f32 * ssq.atanh() + 0.5
}

/// `robidoux`:Robidoux 三次核(乘上 −398/(7+72√2) 的版本,結果會被權重和正規化)。
fn robidoux(c_major_x: f32, c_major_y: f32, c_minor_x: f32, c_minor_y: f32, s: f32, t: f32) -> f32 {
    let q1 = s * c_major_x + t * c_major_y;
    let q2 = s * c_minor_x + t * c_minor_y;
    let r2 = q1 * q1 + q2 * q2;
    if r2 >= 4.0 {
        return 0.0;
    }
    let r = r2.sqrt();
    let sqrt2 = 2.0f64.sqrt();
    let minus_inner_root = ((-103.0 - 36.0 * sqrt2) / (7.0 + 72.0 * sqrt2)) as f32;
    let minus_outer_root = -2.0f32;
    let a3 = -3.0f32;
    let a2 = ((45739.0 + 7164.0 * sqrt2) / 10319.0) as f32;
    let a0 = ((-8926.0 + -14328.0 * sqrt2) / 10319.0) as f32;
    if r2 >= 1.0 {
        (r + minus_inner_root) * (r + minus_outer_root) * (r + minus_outer_root)
    } else {
        r2 * (a3 * r + a2) + a0
    }
}

/// LoHalo(`gegl_sampler_lohalo_get`)。
pub fn lohalo(get: &dyn Fn(i32, i32) -> Px, x: f64, y: f64, jinv: Option<[f64; 4]>) -> Px {
    let (ix_0, iy_0, x_0, y_0) = anchor(x, y);
    let sx: i32 = if x_0 >= 0.0 { 1 } else { -1 };
    let sy: i32 = if y_0 >= 0.0 { 1 } else { -1 };

    let ax = if x_0 >= 0.0 { x_0 } else { -x_0 };
    let ay = if y_0 >= 0.0 { y_0 } else { -y_0 };
    let xt1 = (7.0 / 18.0) as f32 * ax;
    let yt1 = (7.0 / 18.0) as f32 * ay;
    let xt2 = 1.0 - ax;
    let yt2 = 1.0 - ay;
    let fou = (xt1 + (-1.0 / 3.0) as f32) * ax * ax;
    let qua = (yt1 + (-1.0 / 3.0) as f32) * ay * ay;
    let one = ((1.0 / 18.0) as f32 - xt1) * xt2 * xt2;
    let uno = ((1.0 / 18.0) as f32 - yt1) * yt2 * yt2;
    let xt3 = fou - one;
    let yt3 = qua - uno;
    let thr = ax - fou - xt3;
    let tre = ay - qua - yt3;
    let two = xt2 - one + xt3;
    let dos = yt2 - uno + yt3;
    let wx = [one, two, thr, fou];
    let wy = [uno, dos, tre, qua];

    // 列 uno…qua = −1…+2、行 one…fou = −1…+2(乘上符號)。
    let px: [[Px; 4]; 4] = std::array::from_fn(|r| std::array::from_fn(|c| get(ix_0 + sx * (c as i32 - 1), iy_0 + sy * (r as i32 - 1))));
    let mut out = [0.0f32; 4];
    for ch in 0..3 {
        let mut total = 0.0f32;
        for r in 0..4 {
            let row = wx[0] * inverse_sigmoidal(px[r][0][ch])
                + wx[1] * inverse_sigmoidal(px[r][1][ch])
                + wx[2] * inverse_sigmoidal(px[r][2][ch])
                + wx[3] * inverse_sigmoidal(px[r][3][ch]);
            total = if r == 0 { wy[r] * row } else { total + wy[r] * row };
        }
        out[ch] = extended_sigmoidal(total);
    }
    let mut a = 0.0f32;
    for r in 0..4 {
        let row = wx[0] * px[r][0][3] + wx[1] * px[r][1][3] + wx[2] * px[r][2][3] + wx[3] * px[r][3][3];
        a = if r == 0 { wy[r] * row } else { a + wy[r] * row };
    }
    out[3] = a;

    if let Some(e) = ellipse(jinv, 2.0) {
        let (sum, total) = ewa(&e, x_0, y_0, ix_0, iy_0, get, robidoux);
        let beta = ((1.0 - e.theta as f64) / total) as f32;
        for c in 0..4 {
            out[c] = e.theta * out[c] + beta * sum[c];
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn image(f: impl Fn(i32, i32) -> f32) -> impl Fn(i32, i32) -> Px {
        move |x, y| {
            let v = f(x, y);
            [v, v * 0.5, v * 0.25, 1.0]
        }
    }

    #[test]
    fn a_flat_image_stays_flat_whether_it_is_enlarged_or_shrunk() {
        let img = image(|_, _| 0.6);
        for jinv in [None, Some([4.0, 0.0, 0.0, 4.0]), Some([0.3, 0.2, -0.2, 0.3]), Some([3.0, 1.0, 0.0, 0.5])] {
            for (x, y) in [(10.5, 10.5), (10.2, 10.9), (11.0, 9.75)] {
                for f in [nohalo, lohalo] {
                    let p = f(&img, x, y, jinv);
                    assert!((p[0] - 0.6).abs() < 1e-4 && (p[3] - 1.0).abs() < 1e-4, "{jinv:?} {p:?}");
                }
            }
        }
    }

    #[test]
    fn nohalo_passes_through_the_pixels_and_never_overshoots_a_step() {
        // LBB is interpolatory: at a pixel centre the result is that pixel (the values are not on a 0..1 range edge here).
        let img = image(|x, y| ((x * 7 + y * 13) % 11) as f32 / 10.0);
        for (x, y) in [(5, 5), (6, 3), (-2, 4)] {
            let p = nohalo(&img, x as f64 + 0.5, y as f64 + 0.5, None);
            assert!((p[0] - img(x, y)[0]).abs() < 1e-5, "({x},{y}) {} vs {}", p[0], img(x, y)[0]);
        }
        // A hard step: locally bounded, so no halo on either side.
        let step = image(|x, _| if x < 0 { 0.0 } else { 1.0 });
        for i in 0..40 {
            let p = nohalo(&step, -2.0 + i as f64 * 0.1, 3.3, None);
            assert!(p[0] >= -1e-6 && p[0] <= 1.0 + 1e-6, "{}", p[0]);
        }
    }

    #[test]
    fn lohalo_enlarges_with_the_mitchell_weights_and_shrinks_to_the_local_mean() {
        // At a pixel centre the 1-D weights are 1/18, 16/18, 1/18 (B = 1/3 Mitchell-Netravali): a lone value of 1 among 0s
        // goes through the sigmoidal curve, so only the symmetry and the ordering are checked here.
        let dot = image(|x, y| if x == 0 && y == 0 { 1.0 } else { 0.0 });
        let (c, e, f) = (lohalo(&dot, 0.5, 0.5, None)[0], lohalo(&dot, 1.5, 0.5, None)[0], lohalo(&dot, -0.5, 0.5, None)[0]);
        assert!(c > e && (e - f).abs() < 1e-5, "{c} {e} {f}");
        // Shrinking by 4 a vertical stripe pattern (period 2) gives about the mean.
        let stripes = image(|x, _| (x & 1) as f32);
        for f in [nohalo, lohalo] {
            let p = f(&stripes, 20.5, 20.5, Some([4.0, 0.0, 0.0, 4.0]));
            assert!((p[0] - 0.5).abs() < 0.05, "{}", p[0]);
        }
    }

    #[test]
    fn the_sigmoidal_curve_and_its_inverse_undo_each_other_even_outside_0_1() {
        for q in [-0.7f32, -0.1, 0.0, 0.2, 0.5, 0.93, 1.0, 1.4] {
            assert!((inverse_sigmoidal(extended_sigmoidal(q)) - q).abs() < 2e-4, "{q}");
        }
    }
}
