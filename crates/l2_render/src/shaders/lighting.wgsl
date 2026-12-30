// How surfaces reflect light. Shared by everything that is lit.

// The scale and bias for the specular color that result from integrating the
// BRDF over all directions (approximation by Karis 2014).
fn environment_brdf(roughness: f32, n_dot_v: f32) -> vec2f {
    let r = roughness * vec4f(-1.0, -0.0275, -0.572, 0.022) + vec4f(1.0, 0.0425, 1.04, -0.04);
    let a = min(r.x * r.x, exp2(-9.28 * n_dot_v)) * r.x + r.y;
    return vec2f(-1.04, 1.04) * a + r.zw;
}

struct Surface {
    normal: vec3f,
    to_camera: vec3f,
    n_dot_v: f32,
    diffuse_color: vec3f,
    specular_color: vec3f,
    // The square of the roughness.
    alpha: f32,
    // Rough metals bounce light several times between their facets.
    multiple_scattering: vec3f,
}

// The part of the light from one direction that is reflected to the camera.
//
// A light with a visible size has its highlight in a slightly different
// direction, and `source_size`, its radius divided by its distance, widens it.
fn reflected_light(surface: Surface, to_light: vec3f, to_highlight: vec3f, source_size: f32) -> vec3f {
    let half = normalize(surface.to_camera + to_highlight);
    let n_dot_l = saturate(dot(surface.normal, to_highlight));
    let n_dot_h = saturate(dot(surface.normal, half));
    let v_dot_h = saturate(dot(surface.to_camera, half));
    // Cook-Torrance with GGX.
    let a2 = surface.alpha * surface.alpha;
    let widened = min(surface.alpha + 0.33 * source_size, 1.0);
    let w2 = widened * widened;
    let d = (n_dot_h * w2 - n_dot_h) * n_dot_h + 1.0;
    // Using the original width here keeps the wider highlight from gaining energy
    // (Karis 2013).
    let distribution = a2 / (PI * d * d);
    let n_dot_v = surface.n_dot_v;
    let masking = 0.5 / (n_dot_l * sqrt(n_dot_v * n_dot_v * (1.0 - a2) + a2)
        + n_dot_v * sqrt(n_dot_l * n_dot_l * (1.0 - a2) + a2));
    let fresnel = surface.specular_color + (1.0 - surface.specular_color) * pow(1.0 - v_dot_h, 5.0);
    let specular = distribution * masking * fresnel * surface.multiple_scattering;
    let diffuse = surface.diffuse_color / PI * (1.0 - fresnel);
    return diffuse * saturate(dot(surface.normal, to_light)) + specular * n_dot_l;
}

// The light of the sun and of all point lights that a surface reflects to the camera.
// `normal` is that of the geometry, without a normal map.
fn direct_light(surface: Surface, position: vec3f, normal: vec3f, pixel: vec2f) -> vec3f {
    let reflected = reflect(-surface.to_camera, surface.normal);
    var light = vec3f(0.0);
    let to_sun = frame.to_sun.xyz;
    if frame.sun_color.w > 0.0 && dot(surface.normal, to_sun) > 0.0 && dot(normal, to_sun) > 0.0 {
        let visibility = cloud_visibility(position)
            * sun_visibility(position, normal, pixel);
        if visibility > 0.0 {
            light += frame.sun_color.rgb * visibility * sun_tint(position, normal, pixel)
                * reflected_light(surface, to_sun, to_sun, 0.0);
        }
    }

    for (var i = 0u; i < lights.count.x; i++) {
        let source = lights.sources[i];
        let offset = source.position.xyz - position;
        let distance_squared = dot(offset, offset);
        let fraction = distance_squared / (source.position.w * source.position.w);
        if fraction >= 1.0 || dot(surface.normal, offset) <= 0.0 || dot(normal, offset) <= 0.0 {
            continue;
        }
        // The point of the source that is closest to the mirror direction.
        let radius = source.color.w;
        let to_ray = dot(offset, reflected) * reflected - offset;
        let highlight = offset + to_ray * saturate(radius / max(length(to_ray), 1e-6));
        // Falls to zero at the end of the range without a visible edge.
        let fade = 1.0 - fraction * fraction;
        let falloff = fade * fade / max(distance_squared, max(radius * radius, 1e-4));
        let visibility = light_visibility(source, position, normal, pixel);
        if visibility == 0.0 {
            continue;
        }
        let distance = sqrt(distance_squared);
        light += source.color.rgb * falloff
            * visibility
            * reflected_light(surface, offset / distance, normalize(highlight), radius / distance);
    }
    return light;
}
