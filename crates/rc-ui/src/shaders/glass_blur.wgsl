struct Uniforms {
    resolution: vec2<f32>,
    time: f32,
    blur_strength: f32,
    accent_primary: vec4<f32>,
    accent_secondary: vec4<f32>,
    bg_tint: vec4<f32>,
    frost_grain: f32,
    glow_intensity: f32,
    bass_energy: f32,
    has_texture: f32,
};

@group(0) @binding(0) var<uniform> u: Uniforms;
@group(0) @binding(1) var bg_tex: texture_2d<f32>;
@group(0) @binding(2) var bg_samp: sampler;

struct VsOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_main(@builtin(vertex_index) idx: u32) -> VsOut {
    var positions = array<vec2<f32>, 3>(
        vec2<f32>(-1.0, -3.0),
        vec2<f32>(-1.0,  1.0),
        vec2<f32>( 3.0,  1.0),
    );
    let p = positions[idx];
    var out: VsOut;
    out.pos = vec4<f32>(p, 0.0, 1.0);
    out.uv = vec2<f32>((p.x + 1.0) * 0.5, (1.0 - p.y) * 0.5);
    return out;
}

fn hash12(p: vec2<f32>) -> f32 {
    var p3 = fract(vec3<f32>(p.xyx) * 0.1031);
    p3 += dot(p3, p3.yzx + 33.33);
    return fract((p3.x + p3.y) * p3.z);
}

// Спокойное кинематографичное размытие обложки в духе Apple Music / Arc Glass (DirectX 12)
fn sample_cinematic_blur(uv: vec2<f32>, radius: f32) -> vec3<f32> {
    let aspect = u.resolution.x / max(u.resolution.y, 1.0);
    let slow_drift = vec2<f32>(sin(u.time * 0.11) * 0.015, cos(u.time * 0.09) * 0.015);
    let zoom = 0.78 - u.bass_energy * 0.018;
    var base_uv = (uv - vec2<f32>(0.5, 0.5)) * zoom + vec2<f32>(0.5, 0.5) + slow_drift;
    if (aspect > 1.0) {
        base_uv.y = (base_uv.y - 0.5) / aspect + 0.5;
    } else {
        base_uv.x = (base_uv.x - 0.5) * aspect + 0.5;
    }

    if (radius < 0.002) {
        return textureSample(bg_tex, bg_samp, clamp(base_uv, vec2<f32>(0.01), vec2<f32>(0.99))).rgb;
    }

    // Backdrop thumbnail is already CPU pre-blurred (64x64 separable box blur), so 5 hardware
    // bilinear taps produce an identical smooth bokeh with ~5x lower GPU fragment load than 24 taps.
    let spread = vec2<f32>(radius * 0.085, radius * 0.085 * aspect);
    let c0 = textureSample(bg_tex, bg_samp, clamp(base_uv, vec2<f32>(0.01), vec2<f32>(0.99))).rgb;
    let c1 = textureSample(bg_tex, bg_samp, clamp(base_uv + vec2<f32>( spread.x,  spread.y), vec2<f32>(0.01), vec2<f32>(0.99))).rgb;
    let c2 = textureSample(bg_tex, bg_samp, clamp(base_uv + vec2<f32>(-spread.x,  spread.y), vec2<f32>(0.01), vec2<f32>(0.99))).rgb;
    let c3 = textureSample(bg_tex, bg_samp, clamp(base_uv + vec2<f32>( spread.x, -spread.y), vec2<f32>(0.01), vec2<f32>(0.99))).rgb;
    let c4 = textureSample(bg_tex, bg_samp, clamp(base_uv + vec2<f32>(-spread.x, -spread.y), vec2<f32>(0.01), vec2<f32>(0.99))).rgb;
    return c0 * 0.28 + (c1 + c2 + c3 + c4) * 0.18;
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    let uv = in.uv;
    let t = u.time;

    // 1. Глубокая обсидиановая основа с очень мягким верхним студийным светом (без кислотных кругов)
    let top_glow = exp(-length((uv - vec2<f32>(0.32 + 0.08 * sin(t * 0.14), 0.08)) * vec2<f32>(1.1, 1.8)) * 2.2);
    let side_glow = exp(-length((uv - vec2<f32>(0.85, 0.88)) * vec2<f32>(1.3, 1.5)) * 2.4);

    let subtle_pulse = 1.0 + u.bass_energy * 0.22;
    var color = u.bg_tint.rgb;
    color += u.accent_primary.rgb * (top_glow * u.glow_intensity * 0.24 * subtle_pulse);
    color += u.accent_secondary.rgb * (side_glow * u.glow_intensity * 0.12);

    // 2. Плавное кинематографичное просвечивание размытой обложки трека / обоев
    if (u.has_texture > 0.5) {
        let art = sample_cinematic_blur(uv, u.blur_strength);
        // Понижаем кричащую насыщенность, сохраняя богатый глубокий оттенок
        let luma = dot(art, vec3<f32>(0.299, 0.587, 0.114));
        let refined_art = mix(vec3<f32>(luma), art, 0.85) * 0.58;
        let mix_factor = clamp(0.42 * (0.4 + u.glow_intensity * 0.6), 0.12, 0.52);
        color = mix(color, refined_art + u.bg_tint.rgb * 0.35, mix_factor);
    }

    // 3. Деликатная виньетка к краям окна
    let vig = clamp(1.06 - length(uv - vec2<f32>(0.5, 0.48)) * 0.42, 0.68, 1.0);
    color *= vig;

    // 4. Незаметное матовое микро-зерно против полос градиента
    let grain = (hash12(in.pos.xy + fract(t * 0.5) * 32.0) - 0.5) * (0.018 * u.frost_grain);
    color = clamp(color + vec3<f32>(grain), vec3<f32>(0.0), vec3<f32>(1.0));

    return vec4<f32>(color, u.bg_tint.a);
}
