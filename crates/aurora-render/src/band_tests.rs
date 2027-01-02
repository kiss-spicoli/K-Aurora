//! Distance bands: the shader functions of common.wgsl, run on the card as
//! they are written there.

use crate::pipeline_cache::CachedPipelines;

/// The text of function `name` of `source`.
fn function(source: &str, name: &str) -> String {
    let start = source.find(&format!("fn {name}(")).unwrap_or_else(|| panic!("production {name}"));
    let end = start + source[start..].find("\n}\n").expect("the end of a function") + 3;
    source[start..end].to_owned()
}

/// Each of `cases` (WGSL statements setting `frame` and then `out`) run with
/// the production `functions` of common.wgsl. `None` without a card.
fn run(functions: &[&str], cases: &[String]) -> Option<Vec<[f32; 4]>> {
    run_in(crate::common_wgsl(), functions, cases)
}

/// `run` with the functions of another shader's `source`.
fn run_in(source: &str, functions: &[&str], cases: &[String]) -> Option<Vec<[f32; 4]>> {
    let common = source.replace("\r\n", "\n");
    let body: String = functions.iter().map(|name| function(&common, name)).collect();
    let arms: String = cases
        .iter()
        .enumerate()
        .map(|(i, case)| format!("case {i}u: {{ {case} }}\n"))
        .collect();
    let count = cases.len();
    let source = format!(
        "struct Frame {{ band_origin: vec4<f32>, band_edges: vec4<f32>, band_near: vec4<f32>,
            band_mid: vec4<f32>, band_far: vec4<f32>, band_water: vec4<f32> }}
        var<private> frame: Frame;
        @group(0) @binding(0) var<storage, read_write> results: array<vec4<f32>>;
        {body}
        @compute @workgroup_size(1)
        fn cases(@builtin(global_invocation_id) id: vec3<u32>) {{
            if (id.x >= {count}u) {{ return; }}
            frame = Frame();
            var out = vec3<f32>(-1.0);
            switch id.x {{ {arms} default: {{}} }}
            results[id.x] = vec4<f32>(out, 0.0);
        }}"
    );

    let _gpu = crate::test_gpu::lock();
    let instance = wgpu::Instance::default();
    let adapter = pollster::block_on(instance.request_adapter(&Default::default())).ok()?;
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default())).expect("GPU device");
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("band test"),
        source: wgpu::ShaderSource::Wgsl(source.into()),
    });
    let pipeline = device.create_compute_pipeline_cached(&wgpu::ComputePipelineDescriptor {
        label: Some("band test"),
        layout: None,
        module: &module,
        entry_point: Some("cases"),
        compilation_options: Default::default(),
        cache: None,
    });
    let size = (count * 16) as u64;
    let buffer = |usage| {
        device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size,
            usage,
            mapped_at_creation: false,
        })
    };
    let results = buffer(wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC);
    let readback = buffer(wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST);
    let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: None,
        layout: &pipeline.get_bind_group_layout(0),
        entries: &[wgpu::BindGroupEntry {
            binding: 0,
            resource: results.as_entire_binding(),
        }],
    });
    let mut encoder = device.create_command_encoder(&Default::default());
    {
        let mut pass = encoder.begin_compute_pass(&Default::default());
        pass.set_pipeline(&pipeline);
        pass.set_bind_group(0, &group, &[]);
        pass.dispatch_workgroups(count as u32, 1, 1);
    }
    encoder.copy_buffer_to_buffer(&results, 0, &readback, 0, size);
    queue.submit([encoder.finish()]);
    readback.slice(..).map_async(wgpu::MapMode::Read, |_| {});
    device.poll(wgpu::PollType::wait_indefinitely()).expect("poll");
    let bytes = readback.slice(..).get_mapped_range().expect("mapped");
    Some(bytemuck::cast_slice::<u8, [f32; 4]>(&bytes).to_vec())
}

fn near(got: [f32; 4], want: [f32; 3], what: &str) {
    for k in 0..3 {
        assert!((got[k] - want[k]).abs() < 1e-5, "{what}: {got:?}, not {want:?}");
    }
}

// The sun's glint on water takes the band. Above the banded white it rises
// slowly: not as white on a dimmed sea as undimmed, and not one flat gray.
#[test]
fn the_waters_sun_glint_takes_the_band_and_rolls_off_above_its_white() {
    let case = |on: u32, base: f32, glint: f32, band: f32| {
        format!("frame.band_mid.w = {on}.0; out = band_glint(vec3<f32>({base:?}), vec3<f32>({glint:?}), vec3<f32>({band:?}));")
    };
    // above the banded white: band * 0.25 * ln(1 + over/band / 0.25)
    let soft = |glint: f32| 0.25 + 0.25 * 0.25 * (1.0 + (0.02 + glint * 0.25 - 0.25) / 0.25 / 0.25).ln();
    let Some(got) = run(
        &["bands_on", "band_glint"],
        &[
            case(1, 0.02, 50.0, 0.25),
            case(1, 0.1, 50.0, 2.0),
            case(1, 0.1, 0.3, 0.5),
            case(1, 0.6, 50.0, 0.5),
            case(0, 0.4, 50.0, 1.0),
            case(1, 0.4, 50.0, 0.0),
            case(1, 0.02, 5.0, 0.25),
            case(1, 0.02, 20.0, 0.25),
        ],
    ) else {
        return;
    };
    near(got[0], [soft(50.0); 3], "a dimmed sea's sparkle above its white");
    near(got[6], [soft(5.0); 3], "a weaker one is dimmer");
    near(got[7], [soft(20.0); 3], "between the two");
    assert!(got[6][0] > 0.35 && got[7][0] > got[6][0] + 0.05 && got[0][0] > got[7][0] + 0.03 && got[0][0] < 0.7);
    assert!(got[1][0] >= 2.0, "a brightened sea's sparkle reaches its band, clamped after");
    near(got[2], [0.25; 3], "a faint glint takes the band");
    assert!(
        got[3][0] > 0.6 && got[3][0] < 1.8,
        "what is brighter behind dimmed water stays, the glint over it"
    );
    near(got[4], [50.4; 3], "bands off: the plain sum, clamped after");
    near(got[5], [0.4; 3], "a band of nothing gives no glint");
}

// The highlights of lamps on a wet avatar are lamps' light (no bands), and
// how see-through shiny glass is does not follow them (colour only). The
// shading itself has no test bench: its text is checked.
#[test]
fn wet_lamp_highlights_and_glass_glare_stay_out_of_the_bands() {
    let object = crate::object_wgsl().replace("\r\n", "\n");
    for line in [
        "wet_lamps = avatar_wet_local_light(in);",
        "lamps = (local * lamps_left + wet_lamps * ll_final_scale()) * a.atten;",
        "lamps = lamps * lamps_left + wet_lamps;\n",
        "legacy_glare += clamp(max(max(glare_sky.r, glare_sky.g), glare_sky.b), 0.0, 1.0) * env;",
        "glare_sky = both.b_plain * probe_pass_radiance();",
    ] {
        assert!(object.contains(line), "object.wgsl: {line}");
    }
}

// Where the default sky is the only probe, the short way through the probes
// (`FOLD_PROBES_ENABLED == 2u`) keeps the glare's value without the bands, and
// a classic PBR face that no probe reaches mirrors the sky in Far's band. The
// band of a probe is then the sky's, before any code of the other probes, which
// the folded shader leaves out (the shader's text is checked).
#[test]
fn the_sky_alone_is_mirrored_banded_and_its_glare_is_not() {
    let common = crate::common_wgsl().replace("\r\n", "\n");
    let pair = common.split_once("fn sample_probes_pair(").expect("sample_probes_pair").1;
    let short = pair.split_once("if (FOLD_PROBES_ENABLED == 2u) {").expect("the short way").1;
    let short = short.split_once("return out;").expect("its end").0;
    for line in [
        "let cb = probe_tap(0u, pos, b.dir, b, amblit, outside) * w;",
        "out.b_plain = probe_mix(probe_tapped_plain * w, none, sum, 0.0, 0.0, true).rgb;",
    ] {
        assert!(short.contains(line), "sample_probes_pair: {line}");
    }
    let band = common.split_once("fn probe_band(").expect("probe_band").1;
    let band = band.split_once("probe_set.probes[").expect("the other probes").0;
    let alone = "if (FOLD_PROBES_ENABLED == 2u) { return band_sky_reflected(pos); }";
    assert!(band.contains(alone), "probe_band: {alone}");
    let radiance = common.split_once("fn probe_radiance(").expect("probe_radiance").1;
    let radiance = radiance.split_once("\n}\n").expect("its end").0;
    assert!(
        radiance.contains("let sky = mix(sky_color(vec3<f32>(r.x, r.y, max(r.z, -0.2))) * band_sky_reflected(pos), hemi, roughness)"),
        "probe_radiance"
    );
}

// A mirror ray that meets nothing brings the probes' image in the bands of
// what the probes show (the shader's text: it needs rays to run).
#[test]
fn a_missed_mirror_ray_brings_its_image_banded() {
    let rays = include_str!("shaders/rt_reflect.wgsl").replace("\r\n", "\n");
    assert!(
        rays.contains("probe_bands = ProbeBands(params.camera, params.band_edges,"),
        "rt_reflect.wgsl"
    );
    let probes = include_str!("shaders/rt_probes.wgsl").replace("\r\n", "\n");
    assert!(probes.contains("refcol *= seen;"), "rt_probes.wgsl");
    assert!(probes.contains("sky *= probe_bands.far.rgb;"), "rt_probes.wgsl");
}

#[test]
fn the_waters_sparkles_and_crests_take_the_band() {
    let env = crate::env_wgsl().replace("\r\n", "\n");
    for line in [
        "var color = band_glint(mix(fb, radiance, reflectance), glint, band);",
        "fb += max(sun_out + sky_out, vec3<f32>(0.0)) * behind * band;",
        "color = clamp(select(color, vec3<f32>(0.0), color != color), vec3<f32>(0.0), max(band, vec3<f32>(1.0)));",
    ] {
        assert!(env.contains(line), "env.wgsl: {line}");
    }
    // (band_glint gives the sun's glint and the sparkles the band: neither
    // is given it before)
    assert!(
        env.contains("let punctual = glint_lit * shadow;\n"),
        "the glint takes the band once"
    );
}

// The sky's own light is Far's, the same under water and above it.
#[test]
fn the_sky_takes_far() {
    let case = |on: u32| {
        format!("frame.band_mid.w = {on}.0; frame.band_far = vec4<f32>(0.25, 0.5, 2.0, 0.0); out = band_sky(vec3<f32>(1.0, 2.0, 3.0));")
    };
    let Some(got) = run(&["bands_on", "band_sky"], &[case(0), case(1)]) else {
        return;
    };
    near(got[0], [1.0, 2.0, 3.0], "bands off");
    near(got[1], [0.25, 1.0, 6.0], "bands on");
}

// Under water the void takes Far before the water's fog, and the world above
// seen from under water is banded, its sky included (the text is checked).
#[test]
fn under_water_the_sky_takes_the_band_before_the_fog() {
    let env = crate::env_wgsl().replace("\r\n", "\n");
    let sky = env.find("col = band_sky(col);").expect("the sky's band");
    assert!(
        env[sky..].starts_with("col = band_sky(col);\n    if (camera_underwater()) {"),
        "before the fog"
    );
    assert!(env.contains("var color=band_sky(sky_full(incident));"), "the plain underside");
    assert!(env.contains("transmitted=band_sky(sky_full(direction));"), "the enhanced underside");
    let renderer = include_str!("renderer.rs").replace("\r\n", "\n");
    assert!(renderer.contains("air.band_origin = main.band_origin;"), "the air pass");
}

// The tint goes by the picture that is read, whatever the frame reading it is.
#[test]
fn the_tint_goes_by_the_picture_that_is_read() {
    let mode = |mid_w: f32, tinted: bool| {
        let mut bands = [[0.0; 4]; 4];
        bands[2][3] = mid_w;
        crate::gtao::bands_read(bands, tinted)[2][3]
    };
    // a film frame after the first: Show bands set, the last frame untinted
    assert_eq!(mode(1.0, false), 1.0);
    // a photo reading the view's picture, itself drawn without tint
    assert_eq!(mode(1.0, true), 2.0);
    // the first frame after Show bands is switched off, and on
    assert_eq!(mode(1.0, true), 2.0);
    assert_eq!(mode(2.0, false), 1.0);
    assert_eq!(mode(0.0, true), 0.0);
    let exposure = include_str!("shaders/exposure.wgsl").replace("\r\n", "\n");
    assert!(
        exposure.contains("if (p.water.w < 0.0) {\n            return Band(vec3<f32>(1.0), vec2<f32>(0.0), false);"),
        "the void under water"
    );
}

// Show bands' tint is taken out of what is read back from the view: by the
// traced and the screen bounces (the same colours as `band_shown`), and by
// the sun rays' mask.
#[test]
fn show_bands_tint_is_taken_out_of_what_is_read_back() {
    let tint = "mix(vec3<f32>(1.0, 0.32, 0.01), vec3<f32>(0.03, 0.21, 1.0), w.y);";
    let common = crate::common_wgsl();
    assert!(common.contains(tint), "common.wgsl");
    for (name, source) in [
        ("gtao.wgsl", include_str!("shaders/gtao.wgsl")),
        ("rt_gi.wgsl", include_str!("shaders/rt_gi.wgsl")),
    ] {
        assert!(source.contains(tint), "{name}");
        assert!(
            source.contains("own = max(light - tint * k, vec3<f32>(0.0)) / (1.0 - k);"),
            "{name}"
        );
    }
}

// The metering and the two indirect passes take a distance's gain out of a
// pixel. Lamps never took it, so a pixel is not raised above the brightest
// the sun and sky light a surface, unless it is seen brighter than that.
#[test]
fn taking_the_band_out_of_a_pixel_stops_at_what_sun_and_sky_can_light() {
    let case = |c: f32, gain: f32, ceiling: f32| format!("out = band_lit(vec3<f32>({c:?}), vec3<f32>({gain:?}), {ceiling:?});");
    let cases = [
        // a lamp-lit wall at night in a distance four stops down
        case(0.5, 0.0625, 0.02),
        // a sunlit one by day: the plain division
        case(0.3 / 16.0, 0.0625, 1.2),
        // bright behind a dim distance by day (a lamp beside the sun)
        case(1.0, 1.0 / 64.0, 1.2),
        // a brightened distance
        case(2.0, 2.0, 1.2),
        // the lowest brightness of the distance and of the water together
        case(0.3 / 4096.0, 1.0 / 4096.0, 1.2),
        // no band
        case(5.0, 1.0, 1.2),
        // a lamp-lit wall in a tinted distance keeps its hue
        "out = band_lit(vec3<f32>(0.5), vec3<f32>(0.0625, 0.03125, 0.0625), 0.02);".to_string(),
    ];
    let exposure = include_str!("shaders/exposure.wgsl").replace("\r\n", "\n");
    let Some(got) = run_in(&exposure, &["band_lit"], &cases) else {
        return;
    };
    near(got[0], [0.5; 3], "a lamp stays as it is seen");
    near(got[1], [0.3; 3], "a sunlit surface is what it was before the band");
    near(got[2], [1.2; 3], "no more than sun and sky light");
    near(got[3], [1.0; 3], "a brightened distance is divided");
    near(got[4], [0.3; 3], "the lowest gain is undone");
    near(got[5], [5.0; 3], "without a band nothing is cut");
    near(got[6], [0.5; 3], "a lamp takes no tint");
    // the same function in the two passes that read the picture back
    let own = function(&exposure, "band_lit");
    for (name, shader) in [
        ("rt_gi", include_str!("shaders/rt_gi.wgsl")),
        ("gtao", include_str!("shaders/gtao.wgsl")),
    ] {
        assert_eq!(function(&shader.replace("\r\n", "\n"), "band_lit"), own, "{name}");
    }
}

// The metering: Show bands' tint out first, then the gain; the sky and the
// sea, which write no depth, keep the plain division.
#[test]
fn the_metering_takes_out_the_tint_and_holds_surfaces_only() {
    let exposure = include_str!("shaders/exposure.wgsl").replace("\r\n", "\n");
    for line in [
        "mix(vec3<f32>(1.0, 0.32, 0.01), vec3<f32>(0.03, 0.21, 1.0), band.w.y);",
        "if (band.surface) {\n            c = band_lit(c, band.gain, p.band_near.w);",
        "c /= max(band.gain, vec3<f32>(1.0 / 4096.0));",
    ] {
        assert!(exposure.contains(line), "{line}");
    }
}

#[test]
fn the_brightest_sun_and_sky_light_a_surface() {
    let v = glam::Vec3::splat;
    let mut bands = crate::DistanceBands {
        inner: 16.0,
        outer: 64.0,
        near_gain: v(1.0),
        mid_gain: v(1.0),
        far_gain: v(1.0),
        water_gain: v(1.0),
        rays_gain: 1.0,
        show: false,
        light: None,
    };
    let l = bands.lit_ceiling(v(3.0), v(0.1), v(0.2), 1.0, 0.0);
    assert!((l - 1.2).abs() < 1e-5, "{l}");
    // All's ambient gain and the sky's probe ambiance raise the sky's share
    let l = bands.lit_ceiling(v(3.0), v(0.1), v(0.2), 2.0, 3.0);
    assert!((l - 2.2).abs() < 1e-5, "{l}");
    // and so do a distance's own, the most of the three
    bands.light = Some(crate::BandLight {
        sun_gain: [v(1.0), v(2.0), v(0.5)],
        ambient_gain: [v(0.5), v(1.0), v(8.0)],
        ambient_more: [v(0.0); 3],
        sun_more: [v(0.0); 3],
    });
    let l = bands.lit_ceiling(v(3.0), v(0.1), v(0.2), 1.0, 0.0);
    assert!((l - 3.6).abs() < 1e-5, "{l}");
}
