// Original copyright notices of the code this file ports or follows, from the
// Second Life viewer and Firestorm sources (indra/):
//   newview/app_settings/shaders/class1/deferred/exposureF.glsl,
//   newview/llviewerdisplay.cpp, newview/llviewerdisplay.h,
//   newview/app_settings/shaders/class1/deferred/luminanceF.glsl,
//   newview/pipeline.cpp, newview/pipeline.h
//     Copyright (C) 2010-2023, Linden Research, Inc.
//     originally LGPL 2.1 only
// Firestorm's changes to these sources: Copyright (C) The Phoenix Firestorm
// Project, Inc. Translated to Rust and modified by the Aurora Viewer
// contributors from October 2026 on (dates in the Git history). LGPL 2.1 code
// is distributed here under GPL-3.0-or-later.
// See NOTICE.md.

// Automatic exposure of skies that are not classic, in one dispatch of one
// workgroup: the average luminance of a 256 x 256 grid over the middle of
// the scene (luminanceF.glsl and the mip chain LLPipeline::generateLuminance
// builds), then the exposure it calls for, eased towards from the last one
// (exposureF.glsl). Port of luminanceF.glsl / exposureF.glsl
// (indra/newview/app_settings/shaders/class1/deferred, originally LGPL 2.1).
// The result stays on the GPU: exposure.rs copies it into the post pass's
// uniforms, and DLSS reads the whole exposure from `state` (dlss.rs).

struct Params {
    // x seconds since the last update, y RenderDiffuseLuminanceScale,
    // z 1: add the glow, w 1: start from the target (no easing)
    a: vec4<f32>,
    // x RenderDynamicExposureCoefficient (the luminance that calls for the
    // lowest exposure), y lowest exposure, z highest exposure, w easing
    // speed (1/s); w < 0: hold the last exposure (photos)
    b: vec4<f32>,
    // x Preferences' exposure as the post pass takes it (`PostU::exposure`),
    // y above 0: the exposure held at that value (AURORA_EXPOSURE_LOCK),
    // z the level under which a scene is truly dark, w the stops above it
    // over which it stops being (`dark_factor`); z 0: by the average instead
    c: vec4<f32>,
    // Distance bands, as the main view has them (common.wgsl `band_gain`):
    // the edges, and the Near, Mid and Far gains, w of `band_mid` 0 when off
    band_edges: vec4<f32>,
    band_near: vec4<f32>,
    band_mid: vec4<f32>,
    band_far: vec4<f32>,
    // the water's own brightness in Near, Mid and Far (`band_water`)
    band_water: vec4<f32>,
    // xyz the world's up in view space, w the camera's height over the water
    // (0 or less: no water seen from above)
    water: vec4<f32>,
    // clip to view space, for a pixel's distance from the camera
    view_from_clip: mat4x4<f32>,
};

@group(0) @binding(0) var scene: texture_2d<f32>;
@group(0) @binding(1) var depth: texture_depth_2d;
@group(0) @binding(2) var glow: texture_2d<f32>;
@group(0) @binding(3) var<uniform> p: Params;
// [0] the exposure, [1] its target, [2] the average luminance (diagnostics),
// [3] the whole exposure the tone mapping applies, Preferences' times [0]
// (post.wgsl `exposure`), which DLSS reads (dlss.rs `exposure`),
// [4] the log-average luminance (`dark_factor`), [5] exposureF.glsl's own
// exposure, without the dark scene's part and eased as [0] is: what the
// local exposure may give back (local_exposure.wgsl)
@group(0) @binding(4) var<storage, read_write> state: array<f32, 6>;

const SIDE: u32 = 16u;
const GRID: f32 = 256.0;

var<workgroup> partial: array<vec2<f32>, 256>;

// Black counts as this in the log-average.
const LEVEL_FLOOR: f32 = 0.0001220703125; // 2^-13

fn lum(c: vec3<f32>) -> f32 {
    return dot(c, vec3<f32>(0.2126, 0.7152, 0.0722));
}

// What a pixel `c` was before a distance's `gain`: c / gain. Lamps and glow
// never took the gain, so no more than the brightest the sun and sky light a
// surface (`ceiling`), unless the pixel is seen brighter than that.
fn band_lit(c: vec3<f32>, gain: vec3<f32>, ceiling: f32) -> vec3<f32> {
    let lit = c / max(gain, vec3<f32>(1.0 / 4096.0));
    let y = dot(lit, vec3<f32>(0.2126, 0.7152, 0.0722));
    let seen = dot(c, vec3<f32>(0.2126, 0.7152, 0.0722));
    let most = max(seen, ceiling);
    if (y <= most) {
        return lit;
    }
    // (from the seen colour toward the divided one: a lamp-lit pixel never
    // took the tint, and keeps its hue)
    return mix(c, lit, (most - seen) / (y - seen));
}

struct Band {
    gain: vec3<f32>,
    // the weights of Mid and Far, for Show bands' tint
    w: vec2<f32>,
    // a surface the depth knows, not the sky or the sea
    surface: bool,
}

// What the distance bands multiplied the pixel at `uv` by (common.wgsl
// `band_gain` and `band_water_gain`). The exposure meters the picture without
// it, or it would undo the bands. Water writes no depth: where the pixel's ray
// meets the water before any surface, the water's distance counts, and where
// it meets neither, the sky's Far.
fn band_at(uv: vec2<f32>) -> Band {
    let size = textureDimensions(depth);
    let d = textureLoad(depth, min(vec2<u32>(uv * vec2<f32>(size)), size - vec2<u32>(1u)), 0);
    let ndc = uv * vec2<f32>(2.0, -2.0) + vec2<f32>(-1.0, 1.0);
    // (any depth in front of the camera: the ray's direction)
    let on_ray = p.view_from_clip * vec4<f32>(ndc, select(0.5, d, d > 0.0), 1.0);
    let at = on_ray.xyz / on_ray.w;
    var far = -1.0;
    if (d > 0.0) {
        far = length(at);
    }
    var sea = false;
    let down = dot(p.water.xyz, normalize(at));
    if (p.water.w > 0.0 && down < 0.0) {
        let t = p.water.w / -down;
        if (far < 0.0 || t < far) {
            far = t;
            sea = true;
        }
    }
    if (far < 0.0) {
        // (under water the void is the water's fog, which takes no band)
        if (p.water.w < 0.0) {
            return Band(vec3<f32>(1.0), vec2<f32>(0.0), false);
        }
        return Band(p.band_far.rgb, vec2<f32>(1.0), false);
    }
    let e = p.band_edges;
    let w = vec2<f32>(smoothstep(e.x, e.y, far), smoothstep(e.z, e.w, far));
    var gain = mix(mix(p.band_near.rgb, p.band_mid.rgb, w.x), p.band_far.rgb, w.y);
    if (sea) {
        gain *= mix(mix(p.band_water.x, p.band_water.y, w.x), p.band_water.z, w.y);
    }
    return Band(gain, w, d > 0.0 && !sea);
}

// Something of the distances is drawn (Distance Bands: a value of a distance
// or of "All", the sun rays' brightness among them, or the colours of "Show
// the distances"). Off, the metering has no code for them: `Exposure` picks
// the pipeline by `band_mid.w`.
override BANDS: bool = false;

// The luminance of one cell of the grid (luminanceF.glsl).
fn cell_luminance(cell: vec2<u32>) -> f32 {
    let dims = textureDimensions(scene);
    // the middle 60 % of the image, nudged towards the ground ("favor
    // ground over sky"; GL's y points up, ours down)
    let uv = (vec2<f32>(cell) + 0.5) / GRID * 0.6 + vec2<f32>(0.2, 0.3);
    let px = min(vec2<u32>(uv * vec2<f32>(dims)), dims - vec2<u32>(1u));
    var c = textureLoad(scene, px, 0).rgb;
    if (BANDS && p.band_mid.w > 0.5) {
        let band = band_at(uv);
        // Show bands: the tint is no light (common.wgsl `band_shown`)
        if (p.band_mid.w > 1.5) {
            let tint = mix(vec3<f32>(1.0, 0.32, 0.01), vec3<f32>(0.03, 0.21, 1.0), band.w.y);
            let k = 0.4 * max(band.w.x, band.w.y);
            c = max(c - tint * k, vec3<f32>(0.0)) / (1.0 - k);
        }
        if (band.surface) {
            c = band_lit(c, band.gain, p.band_near.w);
        } else {
            c /= max(band.gain, vec3<f32>(1.0 / 4096.0));
        }
    }
    // RenderDiffuseLuminanceScale on everything but what no surface wrote
    // (luminanceF.glsl): the Legacy Viewer reads the G-buffer's flags, cleared
    // to 1, GBUFFER_FLAG_HAS_HDRI (LLViewerDisplay's glClearColor(1, 0, 1, 1)),
    // and the sky's flag; water writes no G-buffer. So the sky and the open sea,
    // empty in the depth prepass here, count in full
    if (textureLoad(depth, px, 0) > 0.0) {
        c *= p.a.y;
    }
    if (p.a.z > 0.5) {
        let g = textureDimensions(glow);
        c += textureLoad(glow, min(vec2<u32>(uv * vec2<f32>(g)), g - vec2<u32>(1u)), 0).rgb;
    }
    // NaN and negative light count as black
    return select(0.0, max(lum(c), 0.0), lum(c) == lum(c));
}

// What a truly dark scene keeps of the exposure, by its log-average
// luminance `level`: 0.4 under `low`, all of it `stops` above. The average
// followed the lamps in view: a dim room lost up to three quarters of a stop
// as one left the view. A lamp moves the log-average by a few hundredths.
fn dark_factor(level: f32, low: f32, stops: f32) -> f32 {
    let t = clamp(log2(max(level, LEVEL_FLOOR) / low) / stops, 0.0, 1.0);
    return 0.4 * pow(2.5, t);
}

@compute @workgroup_size(16, 16)
fn cs_exposure(@builtin(local_invocation_id) lid: vec3<u32>, @builtin(local_invocation_index) li: u32) {
    if (p.b.w < 0.0) {
        // the exposure held; Preferences' may still change
        if (li == 0u) {
            state[3] = state[0] * p.c.x;
        }
        return;
    }
    // each thread sums 16 x 16 cells, interleaved so that neighbouring
    // threads read neighbouring texels
    var sum = vec2<f32>(0.0);
    for (var j = 0u; j < SIDE; j++) {
        for (var i = 0u; i < SIDE; i++) {
            let l = cell_luminance(vec2<u32>(i * SIDE + lid.x, j * SIDE + lid.y));
            sum += vec2<f32>(l, log2(max(l, LEVEL_FLOOR)));
        }
    }
    partial[li] = sum;
    workgroupBarrier();
    for (var n = 128u; n > 0u; n >>= 1u) {
        if (li < n) {
            partial[li] += partial[li + n];
        }
        workgroupBarrier();
    }
    if (li != 0u) {
        return;
    }
    // exposureF.glsl: the brighter the scene up to the coefficient, the
    // closer to the lowest exposure, on a square curve
    let average = partial[0].x / (GRID * GRID);
    let level = exp2(partial[0].y / (GRID * GRID));
    let max_l = max(p.b.x, 1e-4);
    let l = clamp(average, 0.0, max_l) / max_l;
    let curve = mix(p.b.z, p.b.y, l * l);
    var goal = curve;
    // An Aurora difference, on purpose: a truly dark scene stays dark, where the
    // Legacy Viewer lifts it to its highest exposure. Dim interiors and daylight
    // keep the Legacy Viewer's exposure. Not on a sky without exposure (range 1)
    if (p.b.z > 1.0) {
        if (p.c.z > 0.0) {
            goal *= dark_factor(level, p.c.z, p.c.w);
        } else {
            goal *= mix(0.4, 1.0, smoothstep(0.003, 0.015, average));
        }
    }
    // AURORA_EXPOSURE_LOCK: that value whatever the scene (exposure.rs sends
    // it with no easing); the average is still measured, for the log
    if (p.c.y > 0.0) {
        goal = p.c.y;
    }
    // USE_LAST_EXPOSURE: eased towards with the speed of
    // RenderDynamicExposureSpeedError / SpeedTarget
    let prev = state[0];
    var s = goal;
    var kept = curve;
    if (p.a.w < 0.5 && prev > 0.0 && prev == prev) {
        let step = 1.0 - exp(-p.b.w * p.a.x);
        s = mix(prev, goal, step);
        kept = mix(state[5], curve, step);
    }
    state[0] = s;
    state[1] = goal;
    state[2] = average;
    state[3] = s * p.c.x;
    state[4] = level;
    state[5] = kept;
}
