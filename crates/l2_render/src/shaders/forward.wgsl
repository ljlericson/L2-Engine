// Shades surfaces: a physically based material lit by the sun and the sky.

@group(2) @binding(0) var shadow_map: texture_depth_2d_array;
@group(2) @binding(1) var shadow_sampler: sampler_comparison;
@group(2) @binding(2) var sky_diffuse: texture_cube<f32>;
@group(2) @binding(3) var sky_specular: texture_cube<f32>;
@group(2) @binding(4) var sky_sampler: sampler;
@group(2) @binding(5) var ambient_occlusion: texture_2d<f32>;

// How much sunlight reaches a point, from 0 to 1.
//
// The blur grows with the distance between the point and whatever blocks the
// sun, like a real penumbra (percentage-closer soft shadows, Fernando 2005).
fn sun_visibility(position: vec3f, normal: vec3f, pixel: vec2f) -> f32 {
    let noise = pixel_noise(pixel);
    // Use the sharpest cascade that contains the point. The noise hides the seam.
    // Beyond the depth of a map, its contents say nothing about the point.
    var cascade = 0;
    var info: vec4f;
    var coords: vec3f;
    loop {
        if cascade == 4 {
            return 1.0;
        }
        info = frame.cascade_info[cascade];
        // Moving off the surface keeps it from shadowing itself.
        let offset_position = position + normal * info.z * 1.5;
        coords = (frame.cascade_matrices[cascade] * vec4f(offset_position, 1.0)).xyz;
        if max(abs(coords.x), abs(coords.y)) < 0.95 - 0.08 * noise && coords.z < 0.99 {
            break;
        }
        cascade++;
    }
    let uv = coords.xy * vec2f(0.5, -0.5) + 0.5;
    let map_size = f32(textureDimensions(shadow_map).x);
    let width = info.x;
    let depth_range = info.y;
    let texel = info.z;
    let depth = coords.z - 0.5 * texel / depth_range;

    // How depth changes across the surface, so that samples to the side are
    // compared with the depth of the surface there.
    let toward_sun = max(dot(normal, frame.to_sun.xyz), 0.1);
    let slope = vec2f(dot(normal, frame.sun_right.xyz), dot(normal, frame.sun_up.xyz))
        / toward_sun / depth_range;

    let max_radius = 0.02 * width;
    let search_radius = clamp(frame.to_sun.w * 20.0, 2.0 * texel, max_radius);
    var blocker_depth = 0.0;
    var blockers = 0.0;
    const SEARCH_SAMPLES = 16u;
    for (var i = 0u; i < SEARCH_SAMPLES; i++) {
        let offset = disk_sample(i, SEARCH_SAMPLES, noise) * search_radius;
        let sample_uv = uv + offset * vec2f(1.0, -1.0) / width;
        let sample = textureLoad(shadow_map, vec2i(sample_uv * map_size), cascade, 0);
        if sample < depth + dot(offset, slope) {
            blocker_depth += sample;
            blockers += 1.0;
        }
    }
    if blockers == 0.0 {
        return 1.0;
    }
    let distance = max(depth - blocker_depth / blockers, 0.0) * depth_range;
    let radius = clamp(distance * frame.to_sun.w, 1.25 * texel, max_radius);

    var visibility = 0.0;
    const FILTER_SAMPLES = 32u;
    for (var i = 0u; i < FILTER_SAMPLES; i++) {
        let offset = disk_sample(i, FILTER_SAMPLES, noise) * radius;
        let sample_uv = uv + offset * vec2f(1.0, -1.0) / width;
        visibility += textureSampleCompareLevel(
            shadow_map, shadow_sampler, sample_uv, cascade, depth + dot(offset, slope)
        );
    }
    return visibility / f32(FILTER_SAMPLES);
}

// Applies a normal map without precomputed tangents, by deriving the direction
// of the texture's axes from how position and coordinates change on screen.
fn mapped_normal(normal: vec3f, position: vec3f, uv: vec2f) -> vec3f {
    let sample = textureSample(normal_texture, normal_sampler, uv).xyz * 2.0 - 1.0;
    let dx = dpdx(position);
    let dy = dpdy(position);
    let uv_dx = dpdx(uv);
    let uv_dy = dpdy(uv);
    let a = cross(dy, normal);
    let b = cross(normal, dx);
    let orientation = sign(dot(dx, a));
    let u_axis = (a * uv_dx.x + b * uv_dy.x) * orientation;
    let v_axis = (a * uv_dx.y + b * uv_dy.y) * orientation;
    let scale = inverseSqrt(max(max(dot(u_axis, u_axis), dot(v_axis, v_axis)), 1e-30));
    let xy = sample.xy * material.emissive.w * scale;
    // Green points to the top of the texture, while v grows downwards.
    return normalize(u_axis * xy.x - v_axis * xy.y + normal * max(sample.z, 0.01));
}

// The scale and bias for the specular color that result from integrating the
// BRDF over all directions (approximation by Karis 2014).
fn environment_brdf(roughness: f32, n_dot_v: f32) -> vec2f {
    let r = roughness * vec4f(-1.0, -0.0275, -0.572, 0.022) + vec4f(1.0, 0.0425, 1.04, -0.04);
    let a = min(r.x * r.x, exp2(-9.28 * n_dot_v)) * r.x + r.y;
    return vec2f(-1.04, 1.04) * a + r.zw;
}

@fragment
fn fs_main(in: VertexOutput, @builtin(front_facing) front_facing: bool) -> @location(0) vec4f {
    // Sample all textures first: this must not depend on earlier branches.
    let color = base_color(in.uv);
    let metallic_roughness =
        textureSample(metallic_roughness_texture, metallic_roughness_sampler, in.uv);
    let baked_occlusion = textureSample(occlusion_texture, occlusion_sampler, in.uv).r;
    let emissive =
        material.emissive.rgb * textureSample(emissive_texture, emissive_sampler, in.uv).rgb;
    // The back of a double-sided surface is lit from its own side.
    let surface_normal = normalize(select(-in.normal, in.normal, front_facing));
    let normal = mapped_normal(surface_normal, in.world_position, in.uv);
    let normal_change = dot(dpdx(normal), dpdx(normal)) + dot(dpdy(normal), dpdy(normal));
    if color.a < material.alpha_cutoff {
        discard;
    }

    let metallic = saturate(material.metallic * metallic_roughness.b);
    let base_roughness = clamp(material.roughness * metallic_roughness.g, 0.045, 1.0);
    // Highlights smaller than a pixel would flicker, so widen them where the
    // normal changes quickly (Tokuyoshi and Kaplanyan 2019).
    let alpha2 = pow(base_roughness, 4.0) + min(0.5 * normal_change, 0.18);
    let roughness = pow(saturate(alpha2), 0.25);
    let alpha = roughness * roughness;

    let to_camera = normalize(frame.camera_position.xyz - in.world_position);
    let n_dot_v = clamp(dot(normal, to_camera), 1e-3, 1.0);
    let diffuse_color = color.rgb * (1.0 - metallic);
    let specular_color = mix(vec3f(0.04), color.rgb, metallic);
    let brdf = environment_brdf(roughness, n_dot_v);
    let single_scattering = brdf.x + brdf.y;

    // Sunlight.
    let to_sun = frame.to_sun.xyz;
    let n_dot_l = saturate(dot(normal, to_sun));
    var light = vec3f(0.0);
    if frame.sun_color.w > 0.0 && n_dot_l > 0.0 && dot(surface_normal, to_sun) > 0.0 {
        let half = normalize(to_camera + to_sun);
        let n_dot_h = saturate(dot(normal, half));
        let v_dot_h = saturate(dot(to_camera, half));
        // Cook-Torrance with GGX.
        let a2 = alpha * alpha;
        let d = (n_dot_h * a2 - n_dot_h) * n_dot_h + 1.0;
        let distribution = a2 / (PI * d * d);
        let masking = 0.5 / (n_dot_l * sqrt(n_dot_v * n_dot_v * (1.0 - a2) + a2)
            + n_dot_v * sqrt(n_dot_l * n_dot_l * (1.0 - a2) + a2));
        let fresnel = specular_color + (1.0 - specular_color) * pow(1.0 - v_dot_h, 5.0);
        // Rough metals bounce light several times between their facets.
        let multiple_scattering = 1.0 + specular_color * (1.0 / single_scattering - 1.0);
        let specular = distribution * masking * fresnel * multiple_scattering;
        let diffuse = diffuse_color / PI * (1.0 - fresnel);
        let visibility = sun_visibility(in.world_position, surface_normal, in.clip_position.xy);
        light += frame.sun_color.rgb * n_dot_l * visibility * (diffuse + specular);
    }

    // Skylight and light reflected by the ground (Fdez-Aguera 2019). This loses
    // no energy: a white object under a uniformly white sky is invisible.
    let occlusion = textureLoad(ambient_occlusion, vec2i(in.clip_position.xy), 0).r
        * mix(1.0, baked_occlusion, material.occlusion_strength);
    let sky = textureSampleLevel(sky_diffuse, sky_sampler, normal, 0.0).rgb;
    let reflected = reflect(-to_camera, normal);
    let last_mip = f32(textureNumLevels(sky_specular) - 1);
    let reflection = textureSampleLevel(sky_specular, sky_sampler, reflected, roughness * last_mip).rgb;
    let single = specular_color * brdf.x + brdf.y;
    let average_fresnel = specular_color + (1.0 - specular_color) / 21.0;
    let missing = 1.0 - single_scattering;
    let multiple = single * average_fresnel / (1.0 - average_fresnel * missing) * missing;
    let diffuse = diffuse_color * (1.0 - single - multiple);
    // Light in crevices has bounced off the surface itself (Jimenez 2016).
    let bounced_occlusion = max(vec3f(occlusion), ((occlusion * (2.0404 * color.rgb - 0.3324)
        + (0.6417 - 4.7951 * color.rgb)) * occlusion + (2.7552 * color.rgb + 0.6903)) * occlusion);
    let specular_occlusion =
        saturate(pow(n_dot_v + occlusion, exp2(-16.0 * roughness - 1.0)) - 1.0 + occlusion);
    light += (multiple + diffuse) * sky * bounced_occlusion + single * reflection * specular_occlusion;

    // The limit keeps mirror images of the sun from overflowing.
    return vec4f(min(light + emissive, vec3f(1000.0)), 1.0);
}
