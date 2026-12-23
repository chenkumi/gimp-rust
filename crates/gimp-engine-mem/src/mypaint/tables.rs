//! 由 libmypaint `brushsettings.json` 與 GIMP `gimpmybrushsurface.c` 的光譜表產生,不要手改。

#![allow(dead_code)]

/// 設定的名稱與預設值,順序同 libmypaint。
pub(super) const SETTINGS: [(&str, f32); 64] = [
    ("opaque", 1.0),
    ("opaque_multiply", 0.0),
    ("opaque_linearize", 0.9),
    ("radius_logarithmic", 2.0),
    ("hardness", 0.8),
    ("anti_aliasing", 1.0),
    ("dabs_per_basic_radius", 0.0),
    ("dabs_per_actual_radius", 2.0),
    ("dabs_per_second", 0.0),
    ("radius_by_random", 0.0),
    ("speed1_slowness", 0.04),
    ("speed2_slowness", 0.8),
    ("speed1_gamma", 4.0),
    ("speed2_gamma", 4.0),
    ("offset_by_random", 0.0),
    ("offset_by_speed", 0.0),
    ("offset_by_speed_slowness", 1.0),
    ("slow_tracking", 0.0),
    ("slow_tracking_per_dab", 0.0),
    ("tracking_noise", 0.0),
    ("color_h", 0.0),
    ("color_s", 0.0),
    ("color_v", 0.0),
    ("restore_color", 0.0),
    ("change_color_h", 0.0),
    ("change_color_l", 0.0),
    ("change_color_hsl_s", 0.0),
    ("change_color_v", 0.0),
    ("change_color_hsv_s", 0.0),
    ("smudge", 0.0),
    ("smudge_length", 0.5),
    ("smudge_radius_log", 0.0),
    ("eraser", 0.0),
    ("stroke_threshold", 0.0),
    ("stroke_duration_logarithmic", 4.0),
    ("stroke_holdtime", 0.0),
    ("custom_input", 0.0),
    ("custom_input_slowness", 0.0),
    ("elliptical_dab_ratio", 1.0),
    ("elliptical_dab_angle", 90.0),
    ("direction_filter", 2.0),
    ("lock_alpha", 0.0),
    ("colorize", 0.0),
    ("snap_to_pixel", 0.0),
    ("pressure_gain_log", 0.0),
    ("gridmap_scale", 0.0),
    ("gridmap_scale_x", 1.0),
    ("gridmap_scale_y", 1.0),
    ("smudge_length_log", 0.0),
    ("smudge_bucket", 0.0),
    ("smudge_transparency", 0.0),
    ("offset_y", 0.0),
    ("offset_x", 0.0),
    ("offset_angle", 0.0),
    ("offset_angle_asc", 0.0),
    ("offset_angle_view", 0.0),
    ("offset_angle_2", 0.0),
    ("offset_angle_2_asc", 0.0),
    ("offset_angle_2_view", 0.0),
    ("offset_angle_adj", 0.0),
    ("offset_multiplier", 0.0),
    ("posterize", 0.0),
    ("posterize_num", 0.05),
    ("paint_mode", 1.0),
];

/// 輸入的名稱,順序同 libmypaint。
pub(super) const INPUTS: [&str; 18] = [
    "pressure",
    "speed1",
    "speed2",
    "random",
    "stroke",
    "direction",
    "tilt_declination",
    "tilt_ascension",
    "custom",
    "direction_angle",
    "attack_angle",
    "tilt_declinationx",
    "tilt_declinationy",
    "gridmap_x",
    "gridmap_y",
    "viewzoom",
    "barrel_rotation",
    "brush_radius",
];

pub(super) const OPAQUE: usize = 0;
pub(super) const OPAQUE_MULTIPLY: usize = 1;
pub(super) const OPAQUE_LINEARIZE: usize = 2;
pub(super) const RADIUS_LOGARITHMIC: usize = 3;
pub(super) const HARDNESS: usize = 4;
pub(super) const ANTI_ALIASING: usize = 5;
pub(super) const DABS_PER_BASIC_RADIUS: usize = 6;
pub(super) const DABS_PER_ACTUAL_RADIUS: usize = 7;
pub(super) const DABS_PER_SECOND: usize = 8;
pub(super) const RADIUS_BY_RANDOM: usize = 9;
pub(super) const SPEED1_SLOWNESS: usize = 10;
pub(super) const SPEED2_SLOWNESS: usize = 11;
pub(super) const SPEED1_GAMMA: usize = 12;
pub(super) const SPEED2_GAMMA: usize = 13;
pub(super) const OFFSET_BY_RANDOM: usize = 14;
pub(super) const OFFSET_BY_SPEED: usize = 15;
pub(super) const OFFSET_BY_SPEED_SLOWNESS: usize = 16;
pub(super) const SLOW_TRACKING: usize = 17;
pub(super) const SLOW_TRACKING_PER_DAB: usize = 18;
pub(super) const TRACKING_NOISE: usize = 19;
pub(super) const COLOR_H: usize = 20;
pub(super) const COLOR_S: usize = 21;
pub(super) const COLOR_V: usize = 22;
pub(super) const RESTORE_COLOR: usize = 23;
pub(super) const CHANGE_COLOR_H: usize = 24;
pub(super) const CHANGE_COLOR_L: usize = 25;
pub(super) const CHANGE_COLOR_HSL_S: usize = 26;
pub(super) const CHANGE_COLOR_V: usize = 27;
pub(super) const CHANGE_COLOR_HSV_S: usize = 28;
pub(super) const SMUDGE: usize = 29;
pub(super) const SMUDGE_LENGTH: usize = 30;
pub(super) const SMUDGE_RADIUS_LOG: usize = 31;
pub(super) const ERASER: usize = 32;
pub(super) const STROKE_THRESHOLD: usize = 33;
pub(super) const STROKE_DURATION_LOGARITHMIC: usize = 34;
pub(super) const STROKE_HOLDTIME: usize = 35;
pub(super) const CUSTOM_INPUT: usize = 36;
pub(super) const CUSTOM_INPUT_SLOWNESS: usize = 37;
pub(super) const ELLIPTICAL_DAB_RATIO: usize = 38;
pub(super) const ELLIPTICAL_DAB_ANGLE: usize = 39;
pub(super) const DIRECTION_FILTER: usize = 40;
pub(super) const LOCK_ALPHA: usize = 41;
pub(super) const COLORIZE: usize = 42;
pub(super) const SNAP_TO_PIXEL: usize = 43;
pub(super) const PRESSURE_GAIN_LOG: usize = 44;
pub(super) const GRIDMAP_SCALE: usize = 45;
pub(super) const GRIDMAP_SCALE_X: usize = 46;
pub(super) const GRIDMAP_SCALE_Y: usize = 47;
pub(super) const SMUDGE_LENGTH_LOG: usize = 48;
pub(super) const SMUDGE_BUCKET: usize = 49;
pub(super) const SMUDGE_TRANSPARENCY: usize = 50;
pub(super) const OFFSET_Y: usize = 51;
pub(super) const OFFSET_X: usize = 52;
pub(super) const OFFSET_ANGLE: usize = 53;
pub(super) const OFFSET_ANGLE_ASC: usize = 54;
pub(super) const OFFSET_ANGLE_VIEW: usize = 55;
pub(super) const OFFSET_ANGLE_2: usize = 56;
pub(super) const OFFSET_ANGLE_2_ASC: usize = 57;
pub(super) const OFFSET_ANGLE_2_VIEW: usize = 58;
pub(super) const OFFSET_ANGLE_ADJ: usize = 59;
pub(super) const OFFSET_MULTIPLIER: usize = 60;
pub(super) const POSTERIZE: usize = 61;
pub(super) const POSTERIZE_NUM: usize = 62;
pub(super) const PAINT_MODE: usize = 63;

pub(super) const SPECTRAL_R: [f32; 10] = [0.009281362787953, 0.009732627042016, 0.011254252737167, 0.015105578649573, 0.024797924177217, 0.083622585502406, 0.977865045723212, 1.000000000000000, 0.999961046144372, 0.999999992756822];
pub(super) const SPECTRAL_G: [f32; 10] = [0.002854127435775, 0.003917589679914, 0.012132151699187, 0.748259205918013, 1.000000000000000, 0.865695937531795, 0.037477469241101, 0.022816789725717, 0.021747419446456, 0.021384940572308];
pub(super) const SPECTRAL_B: [f32; 10] = [0.537052150373386, 0.546646402401469, 0.575501819073983, 0.258778829633924, 0.041709923751716, 0.012662638828324, 0.007485593127390, 0.006766900622462, 0.006699764779016, 0.006676219883241];
pub(super) const T_MATRIX: [[f32; 10]; 3] = [[0.026595621243689, 0.049779426257903, 0.022449850859496, -0.218453689278271, -0.256894883201278, 0.445881722194840, 0.772365886289756, 0.194498761382537, 0.014038157587820, 0.007687264480513], [-0.032601672674412, -0.061021043498478, -0.052490001018404, 0.206659098273522, 0.572496335158169, 0.317837248815438, -0.021216624031211, -0.019387668756117, -0.001521339050858, -0.000835181622534], [0.339475473216284, 0.635401374177222, 0.771520797089589, 0.113222640692379, -0.055251113343776, -0.048222578468680, -0.012966666339586, -0.001523814504223, -0.000094718948810, -0.000051604594741]];
