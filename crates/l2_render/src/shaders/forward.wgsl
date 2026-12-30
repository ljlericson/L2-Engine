// Shades the surfaces of meshes: a physically based material lit by the sun, point lights
// and the sky.

// What stains and decals look like. See `details.wgsl`.
@group(2) @binding(10) var detail_color: texture_2d<f32>;
@group(2) @binding(11) var detail_finish: texture_2d<f32>;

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

@fragment
fn fs_main(in: VertexOutput, @builtin(front_facing) front_facing: bool) -> @location(0) vec4f {
    // Sample all textures first: this must not depend on earlier branches.
    var color = base_color(in.uv);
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

    let detail = textureLoad(detail_color, vec2i(in.clip_position.xy), 0);
    let finish = textureLoad(detail_finish, vec2i(in.clip_position.xy), 0);
    let bare = 1.0 - finish.g;
    color = vec4f(color.rgb * bare + detail.rgb, color.a);
    let metallic = saturate(material.metallic * metallic_roughness.b) * bare;
    let base_roughness =
        clamp(material.roughness * metallic_roughness.g * (1.0 - detail.a) + finish.r, 0.045, 1.0);
    // Highlights smaller than a pixel would flicker, so widen them where the
    // normal changes quickly (Tokuyoshi and Kaplanyan 2019).
    let alpha2 = pow(base_roughness, 4.0) + min(0.5 * normal_change, 0.18);
    let roughness = pow(saturate(alpha2), 0.25);

    let to_camera = normalize(frame.camera_position.xyz - in.world_position);
    let n_dot_v = clamp(dot(normal, to_camera), 1e-3, 1.0);
    let diffuse_color = color.rgb * (1.0 - metallic);
    let specular_color = mix(vec3f(0.04), color.rgb, metallic);
    let brdf = environment_brdf(roughness, n_dot_v);
    let single_scattering = brdf.x + brdf.y;

    var surface: Surface;
    surface.normal = normal;
    surface.to_camera = to_camera;
    surface.n_dot_v = n_dot_v;
    surface.diffuse_color = diffuse_color;
    surface.specular_color = specular_color;
    surface.alpha = roughness * roughness;
    surface.multiple_scattering = 1.0 + specular_color * (1.0 / single_scattering - 1.0);
    let reflected = reflect(-to_camera, normal);
    var light = direct_light(surface, in.world_position, surface_normal, in.clip_position.xy);

    // Skylight and light reflected by the ground (Fdez-Aguera 2019). This loses
    // no energy: a white object under a uniformly white sky is invisible.
    let occlusion = textureLoad(ambient_occlusion, vec2i(in.clip_position.xy), 0).r
        * mix(1.0, baked_occlusion, material.occlusion_strength);
    let sky = textureSampleLevel(sky_diffuse, linear_sampler, normal, 0.0).rgb;
    let last_mip = f32(textureNumLevels(sky_specular) - 1);
    let reflection = textureSampleLevel(sky_specular, linear_sampler, reflected, roughness * last_mip).rgb;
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
