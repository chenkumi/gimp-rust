//! `GeglRandom`(`gegl/gegl-random.c`)與 GLib 的 `GRand`(梅森旋轉 MT19937):依座標取得可重現的亂數。
//!
//! 移植自 GEGL(LGPL-3.0-or-later)的 `gegl_random_*` 與 GLib 的 `g_rand_*`(LGPL-2.1-or-later);GIMP 以 GPL-3.0-or-later 散布。
//! 做法:三張查表(共 `RANDOM_DATA_SIZE` 個 32 位元值,由 `g_rand_new_with_seed (42)` 依序產生,所有種子共用),
//! 每個種子挑三個不同的質數當三張表的循環長度,`(x, y, n)` 算出索引後三個值互斥或。
//! 未對齊:`z` 在 GEGL 裡也沒用。`g_rand_*` 只移植了用得到的 `int` 與 `double`。

use std::sync::OnceLock;

/// 三張查表的總長度(`RANDOM_DATA_SIZE`)。
const RANDOM_DATA_SIZE: usize = 15101 * 3;

const XPRIME: i64 = 103423;
const YPRIME: i64 = 101359;
const NPRIME: i64 = 101111;

/// 供挑選循環長度的質數(`gegl_random_primes`)。
const PRIMES: [u16; 533] = [
    10007, 10009, 10037, 10039, 10061, 10067, 10069, 10079, 10091, 10093, 10099, 10103, 10111,
    10133, 10139, 10141, 10151, 10159, 10163, 10169, 10177, 10181, 10193, 10211, 10223, 10243,
    10247, 10253, 10259, 10267, 10271, 10273, 10289, 10301, 10303, 10313, 10321, 10331, 10333,
    10337, 10343, 10357, 10369, 10391, 10399, 10427, 10429, 10433, 10453, 10457, 10459, 10463,
    10477, 10487, 10499, 10501, 10513, 10529, 10531, 10559, 10567, 10589, 10597, 10601, 10607,
    10613, 10627, 10631, 10639, 10651, 10657, 10663, 10667, 10687, 10691, 10709, 10711, 10723,
    10729, 10733, 10739, 10753, 10771, 10781, 10789, 10799, 10831, 10837, 10847, 10853, 10859,
    10861, 10867, 10883, 10889, 10891, 10903, 10909, 10937, 10939, 10949, 10957, 10973, 10979,
    10987, 10993, 11003, 11027, 11047, 11057, 11059, 11069, 11071, 11083, 11087, 11093, 11113,
    11117, 11119, 11131, 11149, 11159, 11161, 11171, 11173, 11177, 11197, 11213, 11239, 11243,
    11251, 11257, 11261, 11273, 11279, 11287, 11299, 11311, 11317, 11321, 11329, 11351, 11353,
    11369, 11383, 11393, 11399, 11411, 11423, 11437, 11443, 11447, 11467, 11471, 11483, 11489,
    11491, 11497, 11503, 11519, 11527, 11549, 11551, 11579, 11587, 11593, 11597, 11617, 11621,
    11633, 11657, 11677, 11681, 11689, 11699, 11701, 11717, 11719, 11731, 11743, 11777, 11779,
    11783, 11789, 11801, 11807, 11813, 11821, 11827, 11831, 11833, 11839, 11863, 11867, 11887,
    11897, 11903, 11909, 11923, 11927, 11933, 11939, 11941, 11953, 11959, 11969, 11971, 11981,
    11987, 12007, 12011, 12037, 12041, 12043, 12049, 12071, 12073, 12097, 12101, 12107, 12109,
    12113, 12119, 12143, 12149, 12157, 12161, 12163, 12197, 12203, 12211, 12227, 12239, 12241,
    12251, 12253, 12263, 12269, 12277, 12281, 12289, 12301, 12323, 12329, 12343, 12347, 12373,
    12377, 12379, 12391, 12401, 12409, 12413, 12421, 12433, 12437, 12451, 12457, 12473, 12479,
    12487, 12491, 12497, 12503, 12511, 12517, 12527, 12539, 12541, 12547, 12553, 12569, 12577,
    12583, 12589, 12601, 12611, 12613, 12619, 12637, 12641, 12647, 12653, 12659, 12671, 12689,
    12697, 12703, 12713, 12721, 12739, 12743, 12757, 12763, 12781, 12791, 12799, 12809, 12821,
    12823, 12829, 12841, 12853, 12889, 12893, 12899, 12907, 12911, 12917, 12919, 12923, 12941,
    12953, 12959, 12967, 12973, 12979, 12983, 13001, 13003, 13007, 13009, 13033, 13037, 13043,
    13049, 13063, 13093, 13099, 13103, 13109, 13121, 13127, 13147, 13151, 13159, 13163, 13171,
    13177, 13183, 13187, 13217, 13219, 13229, 13241, 13249, 13259, 13267, 13291, 13297, 13309,
    13313, 13327, 13331, 13337, 13339, 13367, 13381, 13397, 13399, 13411, 13417, 13421, 13441,
    13451, 13457, 13463, 13469, 13477, 13487, 13499, 13513, 13523, 13537, 13553, 13567, 13577,
    13591, 13597, 13613, 13619, 13627, 13633, 13649, 13669, 13679, 13681, 13687, 13691, 13693,
    13697, 13709, 13711, 13721, 13723, 13729, 13751, 13757, 13759, 13763, 13781, 13789, 13799,
    13807, 13829, 13831, 13841, 13859, 13873, 13877, 13879, 13883, 13901, 13903, 13907, 13913,
    13921, 13931, 13933, 13963, 13967, 13997, 13999, 14009, 14011, 14029, 14033, 14051, 14057,
    14071, 14081, 14083, 14087, 14107, 14143, 14149, 14153, 14159, 14173, 14177, 14197, 14207,
    14221, 14243, 14249, 14251, 14281, 14293, 14303, 14321, 14323, 14327, 14341, 14347, 14369,
    14387, 14389, 14401, 14407, 14411, 14419, 14423, 14431, 14437, 14447, 14449, 14461, 14479,
    14489, 14503, 14519, 14533, 14537, 14543, 14549, 14551, 14557, 14561, 14563, 14591, 14593,
    14621, 14627, 14629, 14633, 14639, 14653, 14657, 14699, 14713, 14717, 14723, 14731, 14737,
    14741, 14747, 14753, 14759, 14767, 14771, 14779, 14783, 14797, 14813, 14821, 14827, 14831,
    14843, 14851, 14867, 14869, 14879, 14887, 14891, 14897, 14923, 14929, 14939, 14947, 14951,
    14957, 14969, 14983, 15013, 15017, 15031, 15053, 15061, 15073, 15077, 15083, 15091, 15101,
];

/// GLib 的 `GRand`:MT19937,播種方式是 GLib 自己的(`g_rand_set_seed`:`mt[i] = 69069 · mt[i − 1]`)。
pub(crate) struct GRand {
    mt: [u32; 624],
    index: usize,
}

impl GRand {
    pub(crate) fn new_with_seed(seed: u32) -> Self {
        let mut mt = [0u32; 624];
        mt[0] = seed;
        for i in 1..624 {
            mt[i] = mt[i - 1].wrapping_mul(69069);
        }
        Self { mt, index: 624 }
    }

    /// `g_rand_int`
    pub(crate) fn int(&mut self) -> u32 {
        const N: usize = 624;
        const M: usize = 397;
        if self.index >= N {
            let mag = |y: u32| if y & 1 == 1 { 0x9908_b0df } else { 0 };
            for k in 0..N - M {
                let y = (self.mt[k] & 0x8000_0000) | (self.mt[k + 1] & 0x7fff_ffff);
                self.mt[k] = self.mt[k + M] ^ (y >> 1) ^ mag(y);
            }
            for k in N - M..N - 1 {
                let y = (self.mt[k] & 0x8000_0000) | (self.mt[k + 1] & 0x7fff_ffff);
                self.mt[k] = self.mt[k + M - N] ^ (y >> 1) ^ mag(y);
            }
            let y = (self.mt[N - 1] & 0x8000_0000) | (self.mt[0] & 0x7fff_ffff);
            self.mt[N - 1] = self.mt[M - 1] ^ (y >> 1) ^ mag(y);
            self.index = 0;
        }
        let mut y = self.mt[self.index];
        self.index += 1;
        y ^= y >> 11;
        y ^= (y << 7) & 0x9d2c_5680;
        y ^= (y << 15) & 0xefc6_0000;
        y ^ (y >> 18)
    }

    /// `g_rand_double`:[0, 1)。
    pub(crate) fn double(&mut self) -> f64 {
        const TRANSFORM: f64 = 2.328_306_436_538_696_289_062_5e-10;
        let a = self.int() as f64 * TRANSFORM;
        (a + self.int() as f64) * TRANSFORM
    }
}

fn data() -> &'static [u32] {
    static DATA: OnceLock<Vec<u32>> = OnceLock::new();
    DATA.get_or_init(|| {
        let mut r = GRand::new_with_seed(42);
        (0..RANDOM_DATA_SIZE).map(|_| r.int()).collect()
    })
}

/// `GeglRandom`:一個種子選出的三個質數。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct GeglRandom {
    primes: [usize; 3],
}

impl GeglRandom {
    /// `gegl_random_new_with_seed` / `gegl_random_set_seed`
    pub(crate) fn new(seed: u32) -> Self {
        let n = PRIMES.len() as u32;
        let mut id0 = seed % n;
        let mut id1 = (seed / n) % n;
        let mut id2 = (seed / (n * n)) % n;
        id0 = (id0 + 42) % n;
        id1 = (id1 + 212) % n;
        id2 = (id2 + 17) % n;
        while id0 == id1 || id0 == id2 {
            id0 = (id0 + 1) % n;
        }
        while id1 == id0 || id1 == id2 {
            id1 = (id1 + 1) % n;
        }
        Self { primes: [PRIMES[id0 as usize] as usize, PRIMES[id1 as usize] as usize, PRIMES[id2 as usize] as usize] }
    }

    /// `gegl_random_int`(`z` 不用)。
    pub(crate) fn int(&self, x: i32, y: i32, n: i32) -> u32 {
        // C 的 `x * XPRIME` 是 64 位元有號乘法,和轉成 `guint64` 後取餘數。
        let idx = (x as i64)
            .wrapping_mul(XPRIME)
            .wrapping_add((y as i64).wrapping_mul(YPRIME).wrapping_mul(XPRIME))
            .wrapping_add((n as i64).wrapping_mul(NPRIME).wrapping_mul(YPRIME).wrapping_mul(XPRIME)) as u64;
        let d = data();
        let [p0, p1, p2] = self.primes;
        d[(idx % p0 as u64) as usize] ^ d[p0 + (idx % p1 as u64) as usize] ^ d[p0 + p1 + (idx % p2 as u64) as usize]
    }

    /// `gegl_random_float`:低 16 位元換成 [0, 1)。
    #[allow(dead_code)]
    pub(crate) fn float(&self, x: i32, y: i32, n: i32) -> f32 {
        (self.int(x, y, n) & 0xffff) as f32 * 0.000_015_259_021_896_696_421_75
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_mersenne_twister_core_matches_the_reference_sequence() {
        // MT19937 的標準播種(`init_genrand (5489)`)第一個輸出是 3499211612;GLib 只換了播種,產生器相同。
        let mut r = GRand { mt: [0; 624], index: 624 };
        r.mt[0] = 5489;
        for i in 1..624 {
            r.mt[i] = 1_812_433_253u32.wrapping_mul(r.mt[i - 1] ^ (r.mt[i - 1] >> 30)).wrapping_add(i as u32);
        }
        assert_eq!([r.int(), r.int()], [3_499_211_612, 581_869_302]);
    }

    #[test]
    fn seeds_pick_three_distinct_primes_after_the_documented_shuffle() {
        // 種子 0:索引 (0 + 42, 0 + 212, 0 + 17)。
        let r = GeglRandom::new(0);
        assert_eq!(r.primes, [PRIMES[42] as usize, PRIMES[212] as usize, PRIMES[17] as usize]);
        for seed in [0, 1, 532, 533, 12345, u32::MAX] {
            let p = GeglRandom::new(seed).primes;
            assert!(p[0] != p[1] && p[0] != p[2] && p[1] != p[2], "seed {seed}");
        }
        assert_eq!(PRIMES[0], 10007);
        assert_eq!(PRIMES[532], 15101);
    }

    #[test]
    fn values_depend_on_the_coordinates_and_the_seed_and_repeat() {
        let r = GeglRandom::new(7);
        assert_eq!(r.int(3, 4, 0), r.int(3, 4, 0));
        assert_ne!(r.int(3, 4, 0), r.int(4, 3, 0));
        assert_ne!(r.int(3, 4, 0), r.int(3, 4, 1));
        assert_ne!(r.int(3, 4, 0), GeglRandom::new(8).int(3, 4, 0));
        let f = r.float(10, 20, 2);
        assert!((0.0..1.0).contains(&f));
        // 手算:三張表在同一個索引互斥或。
        let (p0, p1, p2) = (r.primes[0], r.primes[1], r.primes[2]);
        let idx = (5i64 * XPRIME + 6 * YPRIME * XPRIME) as u64;
        let d = data();
        assert_eq!(r.int(5, 6, 0), d[(idx % p0 as u64) as usize] ^ d[p0 + (idx % p1 as u64) as usize] ^ d[p0 + p1 + (idx % p2 as u64) as usize]);
    }

    #[test]
    fn grand_double_stays_below_one() {
        let mut r = GRand::new_with_seed(42);
        assert!((0..1000).map(|_| r.double()).all(|v| (0.0..1.0).contains(&v)));
    }
}
