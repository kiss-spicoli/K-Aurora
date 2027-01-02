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
    let constants: String = common
        .lines()
        .filter(|line| line.starts_with("const BAND_"))
        .map(|line| format!("{line}\n"))
        .collect();
    let body: String = constants + &functions.iter().map(|name| function(&common, name)).collect::<String>();
    let arms: String = cases
        .iter()
        .enumerate()
        .map(|(i, case)| format!("case {i}u: {{ {case} }}\n"))
        .collect();
    let count = cases.len();
    let source = format!(
        "struct Frame {{ band_origin: vec4<f32>, band_edges: vec4<f32>, band_near: vec4<f32>,
            band_mid: vec4<f32>, band_far: vec4<f32>, band_water: vec4<f32>,
            band_light: array<vec4<f32>, 12> }}
        var<private> frame: Frame;
        var<private> picture_share: f32;
        var<private> band_less: f32 = 0.0;
        var<private> band_worn: bool = false;
        const FOLD_NO_BANDS: bool = false;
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
        brightness: v(1.0),
        rays_gain: 1.0,
        avatars: 1.0,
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

// With no distance set the metering has no code for the bands, and the frame's
// words and the metering's pipeline go by the shaders' own tests of the uniforms.
#[test]
fn without_distance_bands_the_metering_has_no_code_for_them() {
    use crate::shader_prune::{functions_of, prune_given};
    let source = include_str!("shaders/exposure.wgsl");
    let module = naga::front::wgsl::parse_str(source).unwrap_or_else(|e| panic!("{}", e.emit_to_string(source)));
    for bands in [false, true] {
        let constants = [("BANDS", f64::from(u8::from(bands)))];
        let mut pruned = module.clone();
        prune_given(&mut pruned, &constants);
        let left = functions_of(&pruned, naga::ShaderStage::Compute, "cs_exposure", &constants);
        assert_eq!(left.iter().any(|f| f == "band_at"), bands, "{left:?}");
    }
    let renderer = include_str!("renderer.rs").replace("\r\n", "\n");
    assert!(renderer.contains("bands: main.band_mid[3] > 0.5 || main.band_light[0][3] > 0.5,"));
    let exposure = include_str!("exposure.rs").replace("\r\n", "\n");
    assert!(exposure.contains("if f.bands[2][3] > 0.5 { &self.banded } else { &self.pipeline }"));
}

#[test]
fn the_meter_takes_the_distances_gains_as_they_are_from_four_stops_down_upward() {
    let v = glam::Vec3::splat;
    let tint = glam::Vec3::new(1.0, 0.318547, 0.005182);
    let colours = crate::BandLight {
        sun_gain: [v(0.5), v(2.0), v(3.0)],
        ambient_gain: [v(4.0), v(0.25), v(6.0)],
        ambient_more: [v(0.1), v(0.2), v(0.3)],
        sun_more: [v(0.4), v(0.5), v(0.6)],
    };
    let bits = |rows: [[f32; 4]; 4]| rows.map(|r| r.map(f32::to_bits));
    let with = |stops: [f32; 3]| {
        let brightness = glam::Vec3::from(stops.map(f32::exp2));
        crate::DistanceBands {
            inner: 10.0,
            outer: 40.0,
            near_gain: tint * brightness.x,
            mid_gain: tint * brightness.y,
            far_gain: tint * brightness.z,
            water_gain: v(1.0),
            brightness,
            rays_gain: 1.0,
            avatars: 1.0,
            show: false,
            light: Some(colours),
        }
    };
    let rows = |b: &crate::DistanceBands| {
        let [edges, mid, far, _, near] = b.uniform(false);
        [edges, near, mid, far]
    };
    for stops in [[-4.0, -4.0, -4.0], [-4.0, 0.0, 2.0], [-2.5, -0.1, -3.9], [2.0, 2.0, 2.0]] {
        let b = with(stops);
        assert_eq!(bits(b.meter_gains(rows(&b))), bits(rows(&b)), "{stops:?}");
    }
    // under it: that distance's gain alone, up to 4 stops down, its tint kept
    let b = with([-6.0, -4.0, -5.0]);
    let (got, was) = (b.meter_gains(rows(&b)), rows(&b));
    for (band, lift) in [(1, 4.0f32), (2, 1.0), (3, 2.0)] {
        for c in 0..3 {
            assert_eq!(got[band][c].to_bits(), (was[band][c] * lift).to_bits(), "{band} {c}");
        }
        assert_eq!(got[band][3].to_bits(), was[band][3].to_bits());
    }
    assert_eq!(got[0], was[0]);
}

#[test]
fn a_flat_avatar_is_pictured_in_the_light_of_its_distance() {
    let v = glam::Vec3::splat;
    let mut bands = crate::DistanceBands {
        inner: 10.0,
        outer: 40.0,
        near_gain: v(1.0),
        mid_gain: v(1.0),
        far_gain: v(1.0),
        water_gain: v(1.0),
        brightness: v(1.0),
        rays_gain: 1.0,
        avatars: 0.25,
        show: false,
        light: None,
    };
    // without colours of the distances the picture is taken as ever
    let (edges, rows, less) = bands.picture_light(100.0);
    assert!(rows.iter().flatten().all(|&x| x == 0.0), "{rows:?}");
    // between two equal edges the shader's `smoothstep` has no defined answer
    assert!(edges[0] < edges[1] && edges[2] < edges[3], "{edges:?}");
    assert_eq!(less, 0.75);
    bands.light = Some(crate::BandLight {
        sun_gain: [v(1.0), v(2.0), v(3.0)],
        ambient_gain: [v(4.0), v(5.0), v(6.0)],
        ambient_more: [v(0.1), v(0.2), v(0.3)],
        sun_more: [v(0.4), v(0.5), v(0.6)],
    });
    // near, at the middle of each edge's blend, and far
    let at = |distance: f32| {
        let (edges, rows, _) = bands.picture_light(distance);
        assert!(edges[0] < edges[1] && edges[2] < edges[3], "{edges:?}");
        for three in rows.as_chunks::<3>().0 {
            assert_eq!(three[0][..3], three[1][..3], "the same at every point");
            assert_eq!(three[0][..3], three[2][..3], "the same at every point");
        }
        assert_eq!(rows[0][3], 1.0, "on");
        [rows[0][0], rows[3][0], rows[6][0], rows[9][0]]
    };
    assert_eq!(at(1.0), [1.0, 4.0, 0.1, 0.4]);
    assert_eq!(at(20.0), [2.0, 5.0, 0.2, 0.5]);
    assert_eq!(at(500.0), [3.0, 6.0, 0.3, 0.6]);
    let halfway = (10.0 / 1.25 + 10.0 * 1.25) * 0.5;
    assert!((at(halfway)[0] - 1.5).abs() < 1e-5, "{:?}", at(halfway));
}

// A flat avatar's picture is lit by the shader's own functions, with the values
// `picture_light` hands out and the renderer passes on: each point of it takes
// the colour of its avatar's distance, wherever it stands.
#[test]
fn a_flat_avatars_picture_takes_the_light_of_its_distance_gpu() {
    let renderer = include_str!("renderer.rs").replace("\r\n", "\n");
    assert!(renderer.contains("(u.band_edges, u.band_light, u.band_water[3]) = bands.picture_light("));
    let v = glam::Vec3::splat;
    let bands = crate::DistanceBands {
        inner: 10.0,
        outer: 40.0,
        near_gain: v(1.0),
        mid_gain: v(1.0),
        far_gain: v(1.0),
        water_gain: v(1.0),
        brightness: v(1.0),
        rays_gain: 1.0,
        avatars: 1.0,
        show: false,
        light: Some(crate::BandLight {
            sun_gain: [v(1.0), v(2.0), v(3.0)],
            ambient_gain: [v(4.0), v(5.0), v(6.0)],
            ambient_more: [v(0.0); 3],
            sun_more: [v(0.0); 3],
        }),
    };
    let (edges, rows, _) = bands.picture_light(500.0);
    // (asserted here too: a card may give the row's colour between equal edges)
    assert!(edges[0] < edges[1] && edges[2] < edges[3], "{edges:?}");
    let vec4 = |x: [f32; 4]| format!("vec4<f32>({:?}, {:?}, {:?}, {:?})", x[0], x[1], x[2], x[3]);
    let mut frame = format!("frame.band_edges = {};", vec4(edges));
    for (i, row) in rows.into_iter().enumerate() {
        frame += &format!(" frame.band_light[{i}] = {};", vec4(row));
    }
    // (the picture's frame has no `band_origin`: any point may be any distance)
    let points = [0.0f32, 9.0, 40.0, 4000.0, 360_000.0];
    let cases: Vec<String> = points
        .iter()
        .flat_map(|x| ["band_sun_gain", "band_ambient_gain"].map(|f| format!("{frame} out = {f}(vec3<f32>({x:?}, 0.0, 0.0));")))
        .collect();
    let functions = [
        "band_own",
        "band_light_on",
        "band_light_row",
        "band_sun_gain",
        "band_ambient_gain",
        "band_weights",
    ];
    let Some(got) = run(&functions, &cases) else { return };
    for (x, pair) in points.iter().zip(got.as_chunks::<2>().0) {
        near(pair[0], [3.0; 3], &format!("sun at {x}"));
        near(pair[1], [6.0; 3], &format!("ambient at {x}"));
    }
}

// "On avatars" (Aurora's own): an avatar's surface takes its distance's gain to
// that power, exactly 1 at 0 %, and what it mirrors stays as bright as it is.
#[test]
fn an_avatar_takes_its_share_of_a_distance() {
    // Mid all over: a point past the first edge, far before the second
    let case = |less: &str, avatar: bool, out: &str| {
        format!(
            "frame.band_edges = vec4<f32>(1.0, 2.0, 100.0, 200.0); frame.band_mid = vec4<f32>(0.0, 0.25, 4.0, 1.0);
             frame.band_far = vec4<f32>(0.1, 0.2, 0.3, 0.0); frame.band_water.w = {less}; band_take({avatar});
             let p = vec3<f32>(10.0, 0.0, 0.0); out = {out};"
        )
    };
    let own = "band_own(band_gain(p))";
    let cases = [
        case("0.0", true, own),
        case("0.5", true, own),
        case("1.0", true, own),
        case("1.0", false, own),
        case("0.5", true, "band_sky_reflected(p) * band_own(band_gain(p))"),
        case("0.5", true, "band_unbanded(vec3<f32>(10.0, 0.0, 0.0)) * vec3<f32>(0.0, 0.5, 2.0)"),
    ];
    let functions = [
        "bands_on",
        "band_weights",
        "band_gain",
        "band_take",
        "band_own",
        "band_sky_reflected",
        "band_unbanded",
    ];
    let Some(got) = run(&functions, &cases) else {
        return;
    };
    near(got[0], [0.0, 0.25, 4.0], "all of it");
    near(got[1], [0.0, 0.5, 2.0], "half the stops");
    near(got[2], [1.0, 1.0, 1.0], "none of it, a gain of 0 too");
    near(got[3], [0.0, 0.25, 4.0], "not an avatar");
    near(got[4], [0.0, 0.2, 0.3], "the sky mirrored at the sky's brightness");
    // (1 over the surface's own 0.5 and 2; a gain of 0 is held to 1e-3)
    near(got[5], [0.0, 1.0, 1.0], "a planar image gives back the surface's own");
}

// The surface takes "On avatars", the haze in front of it does not: it is the
// air's light, the same before an avatar as beside it.
#[test]
fn the_haze_takes_the_distance_and_the_surface_its_share() {
    let object = include_str!("shaders/object.wgsl").replace("\r\n", "\n");
    for line in [
        "band_take((rec.flags.x & FLAG_SKINNED) != 0u || (rec.identity.x & RECORD_WORN) != 0u);",
        "let far_gain = band_gain(in.world_pos);\n    let gain = band_avatar_gain(col - lamps, in.world_pos);",
        "band_haze(apply_fog_known(col, in.world_pos, in_water), in.world_pos, far_gain, in_water);",
        "band_take(true);\n    let gain = band_gain(in.world_pos);\n    col = band_split(col, lamps, band_avatar_gain(col - lamps, in.world_pos));",
    ] {
        assert!(object.contains(line), "object.wgsl: {line}");
    }
    let common = crate::common_wgsl();
    assert!(common.contains("const RECORD_WORN: u32 = 0x80000000u;"));
    assert_eq!(crate::DrawRecord::WORN, 1 << 31);
}

/// The value of `const name: f32` in common.wgsl.
fn shader_const(name: &str) -> f32 {
    let common = crate::common_wgsl();
    let start = common.find(&format!("const {name}: f32 = ")).expect("the constant") + name.len() + 14;
    let len = common[start..].find(';').expect("its end");
    common[start..start + len].parse().expect("a number")
}

#[test]
fn a_bound_avatar_keeps_the_order_of_its_tones_gpu() {
    let (floor, ceiling) = (shader_const("BAND_FLOOR") / 2.0, shader_const("BAND_CEILING") / 2.0);
    let tones = [0.0f32, 0.001, 0.003, 0.006, 0.012, 0.05, 0.2, 0.4, 0.5, 0.52, 0.9, 2.0];
    let stops = [-6.0f32, -4.0, -2.0, -1.0, -0.001, 0.0, 0.001, 1.0, 2.0];
    // (the light that comes out: the tone times the gain it takes)
    let case = |tone: f32, gain: [f32; 3]| {
        let [r, g, b] = gain;
        format!("out = vec3<f32>({tone:?}) * band_held(vec3<f32>({tone:?}), vec3<f32>({r:?}, {g:?}, {b:?}), {floor:?}, {ceiling:?});")
    };
    let mut cases: Vec<String> = stops.iter().flat_map(|s| tones.map(|t| case(t, [s.exp2(); 3]))).collect();
    // a tint of luminance 1 is no change of brightness, and stays as it is
    let tint = [1.5, (1.0 - 0.2126 * 1.5 - 0.0722) / 0.7152, 1.0];
    cases.extend(tones.map(|t| case(t, tint)));
    let Some(got) = run(&["band_held"], &cases) else { return };
    let (rows, tinted) = got.split_at(stops.len() * tones.len());
    for (s, row) in stops.iter().zip(rows.chunks(tones.len())) {
        let gain = s.exp2();
        let mut last = 0.0;
        for (&t, out) in tones.iter().zip(row) {
            let out = out[0];
            let slack = 1e-5 + t * 2e-3;
            assert!(out >= last - 1e-6, "{s} stops, {t}: {out} after {last}");
            last = out;
            if s.abs() < 0.01 {
                assert!((out - t).abs() <= slack, "{s} stops, {t}: {out}");
            } else if gain < 1.0 {
                assert!(out <= t + slack && out >= 0.8 * t.min(floor), "{s} stops, {t}: {out}");
            } else {
                assert!(out >= t - slack && out <= t.max(ceiling) + slack, "{s} stops, {t}: {out}");
            }
        }
    }
    // more stops never give less light
    for (i, &t) in tones.iter().enumerate() {
        let column: Vec<f32> = rows.chunks(tones.len()).map(|row| row[i][0]).collect();
        assert!(column.is_sorted_by(|a, b| *b >= *a - 1e-6), "{t}: {column:?}");
    }
    for (&t, out) in tones.iter().zip(tinted) {
        near(*out, tint.map(|c| c * t), &format!("tint at {t}"));
    }
}

// The floor and ceiling are of the exposed picture: a changed exposure in the
// row's w changes the gain, and an avatar only is held.
#[test]
fn the_bound_goes_by_the_exposure_in_the_frame_gpu() {
    let row = crate::DistanceBands::EXPOSURE_ROW;
    let floor = shader_const("BAND_FLOOR");
    let case = |avatar: bool, exposure: f32| {
        format!(
            "frame.band_edges = vec4<f32>(1.0, 2.0, 100.0, 200.0); frame.band_mid = vec4<f32>(0.015625, 0.015625, 0.015625, 1.0);
             frame.band_far = vec4<f32>(1.0); frame.band_light[{row}].w = {exposure:?}; band_take({avatar});
             out = band_avatar_gain(vec3<f32>(1.0), vec3<f32>(10.0, 0.0, 0.0));"
        )
    };
    let functions = [
        "bands_on",
        "band_weights",
        "band_gain",
        "band_take",
        "band_own",
        "band_held",
        "band_avatar_gain",
    ];
    let cases = [case(true, 1.0), case(true, 4.0), case(false, 1.0)];
    let Some(got) = run(&functions, &cases) else {
        return;
    };
    let g = 0.015625f32;
    for (exposure, out) in [1.0f32, 4.0].into_iter().zip(&got) {
        let held = held_darker(g, 1.0, floor / exposure);
        assert!((out[0] - held).abs() < 1e-5, "{exposure}: {out:?}, not {held}");
    }
    near(got[2], [g; 3], "the ground takes the distance alone");
}

/// common.wgsl `band_held`'s darkening, for a gray of `light` and a gray gain.
fn held_darker(gain: f32, light: f32, floor: f32) -> f32 {
    let r = light / floor;
    gain + (1.0 - gain) * (1.0 + r * r * r * r).powf(-0.25)
}

// What a flat avatar's picture keeps of each texel: the local lights' share of
// its brightness, only in a view that asks for it.
#[test]
fn a_picture_keeps_the_local_lights_share_of_its_brightness_gpu() {
    let case = |on: u32, col: &str, lamps: &str| {
        format!(
            "frame.band_light[1].w = {on}.0; picture_lamp_share(vec3<f32>({col}), vec3<f32>({lamps})); \
             out = vec3<f32>(picture_share);"
        )
    };
    let Some(got) = run(
        &["picture_lamp_share"],
        &[
            case(1, "0.8", "0.2"),
            case(1, "1.0", "1.0, 0.0, 0.0"),
            case(0, "0.8", "0.2"),
            case(1, "0.0", "0.0"),
            case(1, "0.5", "0.75"),
        ],
    ) else {
        return;
    };
    near(got[0], [0.25; 3], "a quarter of a neutral texel");
    near(got[1], [0.2126; 3], "by brightness, not by channel");
    near(got[2], [0.0; 3], "no share kept outside such a picture");
    near(got[3], [0.0; 3], "a black texel");
    near(got[4], [1.0; 3], "never more than all of it");
}

/// `x` as a half float; exact for the short fractions a test writes.
fn half(x: f32) -> u16 {
    if x == 0.0 {
        return 0;
    }
    let bits = x.to_bits();
    let exponent = ((bits >> 23) & 0xff) + 15 - 127;
    (((bits >> 16) & 0x8000) | (exponent << 10) | ((bits >> 13) & 0x3ff)) as u16
}

/// object.wgsl's `impostor_sample` on a picture of 16 texels a side (two a
/// tile) whose first tile is `texels`, asked at `asks` (position in texels,
/// card flags): what it returns and the lamps' light it sets aside, for each.
/// `None` without a card.
fn sample_cards(texels: [[f32; 4]; 4], asks: &[([f32; 2], u32)]) -> Option<Vec<([f32; 4], [f32; 4])>> {
    let object = include_str!("shaders/object.wgsl").replace("\r\n", "\n");
    let constants: String = object
        .lines()
        .filter(|line| line.starts_with("const IMPOSTOR_"))
        .map(|line| format!("{line}\n"))
        .collect();
    let calls: String = asks
        .iter()
        .enumerate()
        .map(|(i, ([x, y], flags))| {
            format!(
                "{{ impostor_lamps = vec3<f32>(0.0); \
                 let t = impostor_sample(SpriteOut(vec2<f32>({x:?}, {y:?}) / 16.0, {flags}u)); \
                 results[{}u] = t; results[{}u] = vec4<f32>(impostor_lamps, 0.0); }}\n",
                2 * i,
                2 * i + 1
            )
        })
        .collect();
    let source = format!(
        "struct SpriteOut {{ uv: vec2<f32>, tile: u32 }}
        {constants}
        const impostor_tiles_per_row: f32 = 8.0;
        @group(0) @binding(0) var<storage, read_write> results: array<vec4<f32>>;
        @group(0) @binding(1) var impostor_atlas: texture_2d_array<f32>;
        @group(0) @binding(2) var impostor_sampler: sampler;
        var<private> impostor_lamps: vec3<f32>;
        {}
        @compute @workgroup_size(1)
        fn cases() {{ {calls} }}",
        function(&object, "impostor_sample")
    );

    let _gpu = crate::test_gpu::lock();
    let instance = wgpu::Instance::default();
    let adapter = pollster::block_on(instance.request_adapter(&Default::default())).ok()?;
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default())).expect("GPU device");
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("card sample test"),
        source: wgpu::ShaderSource::Wgsl(source.into()),
    });
    let pipeline = device.create_compute_pipeline_cached(&wgpu::ComputePipelineDescriptor {
        label: Some("card sample test"),
        layout: None,
        module: &module,
        entry_point: Some("cases"),
        compilation_options: Default::default(),
        cache: None,
    });
    let extent = wgpu::Extent3d {
        width: 16,
        height: 16,
        depth_or_array_layers: 1,
    };
    let atlas = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("card sample picture"),
        size: extent,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba16Float,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    let mut halves = vec![[0u16; 4]; 16 * 16];
    for (i, texel) in texels.iter().enumerate() {
        halves[(i / 2) * 16 + i % 2] = texel.map(half);
    }
    queue.write_texture(
        atlas.as_image_copy(),
        bytemuck::cast_slice(&halves),
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(16 * 8),
            rows_per_image: None,
        },
        extent,
    );
    let view = atlas.create_view(&wgpu::TextureViewDescriptor {
        dimension: Some(wgpu::TextureViewDimension::D2Array),
        ..Default::default()
    });
    let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
        mag_filter: wgpu::FilterMode::Linear,
        min_filter: wgpu::FilterMode::Linear,
        ..Default::default()
    });
    let size = (asks.len() * 32) as u64;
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
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: results.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::TextureView(&view),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: wgpu::BindingResource::Sampler(&sampler),
            },
        ],
    });
    let mut encoder = device.create_command_encoder(&Default::default());
    {
        let mut pass = encoder.begin_compute_pass(&Default::default());
        pass.set_pipeline(&pipeline);
        pass.set_bind_group(0, &group, &[]);
        pass.dispatch_workgroups(1, 1, 1);
    }
    encoder.copy_buffer_to_buffer(&results, 0, &readback, 0, size);
    queue.submit([encoder.finish()]);
    readback.slice(..).map_async(wgpu::MapMode::Read, |_| {});
    device.poll(wgpu::PollType::wait_indefinitely()).expect("poll");
    let bytes = readback.slice(..).get_mapped_range().expect("mapped");
    let values = bytemuck::cast_slice::<u8, [f32; 4]>(&bytes);
    Some(values.as_chunks::<2>().0.iter().map(|pair| (pair[0], pair[1])).collect())
}

// A card reads coverage and the local lights' light apart from a picture whose
// alpha is their sum, and its outline is the one of a picture without shares.
#[test]
fn a_card_reads_coverage_and_the_lamps_share_apart_gpu() {
    // solid with half its light from lamps, beside an empty texel; under
    // them solid with none, beside another empty one
    let texels = [
        [0.5, 0.25, 0.125, 1.5],
        [0.0, 0.0, 0.0, 0.0],
        [0.5, 0.25, 0.125, 1.0],
        [0.0, 0.0, 0.0, 0.0],
    ];
    let shares = crate::IMPOSTOR_SHARES | crate::IMPOSTOR_USE_SHARES;
    let (solid, edge, between) = ([0.5, 0.5], [1.0, 0.5], [0.5, 1.0]);
    let Some(got) = sample_cards(
        texels,
        &[(solid, shares), (edge, shares), (between, shares), (edge, 0), (between, 0)],
    ) else {
        return;
    };
    let close = |got: [f32; 4], want: [f32; 4], what: &str| {
        for k in 0..4 {
            assert!((got[k] - want[k]).abs() < 0.01, "{what}: {got:?}, not {want:?}");
        }
    };
    close(
        got[0].0,
        [0.5, 0.25, 0.125, 1.0],
        "a solid texel is covered once, not one and a half times",
    );
    close(got[0].1, [0.25, 0.125, 0.0625, 0.0], "half its light is the lamps'");
    close(got[1].0, [0.25, 0.125, 0.0625, 0.5], "half covered at the outline");
    close(got[1].1, [0.125, 0.0625, 0.03125, 0.0], "and half of the lamps' light");
    close(got[2].0, [0.5, 0.25, 0.125, 1.0], "between two solid texels");
    close(got[2].1, [0.125, 0.0625, 0.03125, 0.0], "a quarter of it the lamps'");
    // a card without the flag is filtered as it always was, and sets no lamps
    // aside: the same picture read wrongly would be too covered
    close(got[3].0, [0.25, 0.125, 0.0625, 0.75], "the raw alpha");
    close(got[4].0, [0.5, 0.25, 0.125, 1.25], "the raw alpha of two solid texels");
    assert_eq!(got[3].1, [0.0; 4]);
}

// The card's flags and its tile share one number, on both sides alike.
#[test]
fn the_cards_flags_are_the_shaders_and_leave_the_tile_alone() {
    let object = include_str!("shaders/object.wgsl");
    for (name, value) in [
        ("IMPOSTOR_FULLBRIGHT", crate::IMPOSTOR_FULLBRIGHT),
        ("IMPOSTOR_PENDING", crate::IMPOSTOR_PENDING),
        ("IMPOSTOR_SHARES", crate::IMPOSTOR_SHARES),
        ("IMPOSTOR_USE_SHARES", crate::IMPOSTOR_USE_SHARES),
        ("IMPOSTOR_TILE_MASK", crate::IMPOSTOR_TILE_MASK),
    ] {
        let line = format!("const {name}: u32 = {value:#010x}u;");
        assert!(object.contains(&line), "object.wgsl: {line}");
    }
    let flags = crate::IMPOSTOR_FULLBRIGHT | crate::IMPOSTOR_PENDING | crate::IMPOSTOR_SHARES | crate::IMPOSTOR_USE_SHARES;
    assert_eq!(flags & crate::IMPOSTOR_TILE_MASK, 0);
    const { assert!(crate::IMPOSTOR_MAX_TILES <= crate::IMPOSTOR_TILE_MASK) };
}
