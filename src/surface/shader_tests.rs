//! Compiles the surface WESL modules with naga, so shader errors fail `cargo test`.

use crate::baked_lighting::shader_tests::{BAKED_DATA, TRIANGLES};
use crate::dynamic_geometry::shader_tests::{DISTANCE_CUBES, LIGHT_BVH, SKY_PROBES, SUN_MAP};
use crate::environment::shader_tests::SKY;
use crate::light::shader_tests::{AREA, LIGHT_TYPES, LTC, SUN};
use crate::light_clusters::shader_tests::CLUSTERS;
use crate::realtime_shadows::shader_tests::{SUN_VSM, VSM};
use crate::reflection_probes::shader_tests::PROBES;
use crate::shared::wesl_check::{
    MATERIAL_CONSTANTS as CONSTANTS, SHARED_TYPES, compile, shared_variant,
};
use crate::shared::{RuntimeQuality, ShaderFeatures, ShaderVariant};

pub(crate) const BINDINGS: (&str, &str) = (
    "dynlight::surface::shaders::bindings",
    include_str!("shaders/bindings.wesl"),
);
pub(crate) const BRDF: (&str, &str) = (
    "dynlight::surface::shaders::brdf",
    include_str!("shaders/brdf.wesl"),
);
pub(crate) const LIGHT_PROCESSOR: (&str, &str) = (
    "dynlight::surface::shaders::light_processor",
    include_str!("shaders/light_processor.wesl"),
);
pub(crate) const SKY_LIGHT: (&str, &str) = (
    "dynlight::surface::shaders::sky_light",
    include_str!("shaders/sky_light.wesl"),
);
pub(crate) const LIGHTING: (&str, &str) = (
    "dynlight::surface::shaders::lighting",
    include_str!("shaders/lighting.wesl"),
);
pub(crate) const SHADE: (&str, &str) = (
    "dynlight::surface::shaders::shade",
    include_str!("shaders/shade.wesl"),
);

pub(crate) fn surface_modules() -> Vec<(&'static str, &'static str)> {
    vec![
        CONSTANTS,
        SHARED_TYPES,
        shared_variant(ShaderVariant::default()),
        LIGHT_TYPES,
        LTC,
        AREA,
        SUN,
        BAKED_DATA,
        TRIANGLES,
        LIGHT_BVH,
        DISTANCE_CUBES,
        SUN_MAP,
        SKY_PROBES,
        VSM,
        SUN_VSM,
        CLUSTERS,
        SKY,
        PROBES,
        BINDINGS,
        BRDF,
        LIGHT_PROCESSOR,
        SKY_LIGHT,
        LIGHTING,
        SHADE,
    ]
}

fn has_function(module: &naga::Module, name: &str) -> bool {
    module
        .functions
        .iter()
        .any(|(_, function)| function.name.as_deref() == Some(name))
}

#[test]
fn lighting_compiles_and_validates() {
    let module = compile(LIGHTING.0, &surface_modules(), &[]);
    for name in [
        "surface_light",
        "dynamic_surface_light",
        "baked_surface_light",
    ] {
        assert!(has_function(&module, name), "{name} is missing");
    }
}

#[test]
fn lighting_compiles_in_every_variant() {
    for quality in [
        RuntimeQuality::IntegratedGraphics,
        RuntimeQuality::Low,
        RuntimeQuality::Medium,
        RuntimeQuality::High,
    ] {
        let without_bvh = ShaderFeatures {
            light_bvh: false,
            ..ShaderFeatures::ALL
        };
        // What a scene of realtime lights and no bake gets from `FeatureSelection::Automatic`.
        let realtime_unbaked = ShaderFeatures {
            realtime_lights: true,
            unbaked_meshes: true,
            ..ShaderFeatures::NONE
        };
        for features in [
            ShaderFeatures::ALL,
            ShaderFeatures::NONE,
            without_bvh,
            realtime_unbaked,
        ] {
            let mut modules = surface_modules();
            modules[2] = shared_variant(ShaderVariant { quality, features });
            compile(SHADE.0, &modules, &[]);
        }
    }
}

#[test]
fn shading_compiles_with_and_without_uvs() {
    for uvs in [false, true] {
        for metallic in [false, true] {
            let flags = [("VERTEX_UVS_A", uvs), ("METALLIC_SHADING", metallic)];
            let module = compile(SHADE.0, &surface_modules(), &flags);
            assert!(has_function(&module, "shade"));
            assert!(has_function(&module, "apply_normal_map"));
        }
    }
}

/// `dynlit.wesl` and `dynlit_vertex.wesl` import Bevy's modules, which naga can't resolve here,
/// so the lighting they call compiles under every def matrix of the baked path, and the two
/// shaders are checked to pass the receiver on at the location `RECEIVER_LOCATION` names.
#[test]
fn merged_receivers_compile_with_either_primitive_source() {
    use crate::baked_lighting::RECEIVER_LOCATION;
    for primitive in ["PRIMITIVE_INDEX", "TRIANGLE_ID"] {
        for external in [false, true] {
            let flags = [
                ("MERGED_RECEIVERS", true),
                (primitive, true),
                ("DYNLIGHT_EXTERNAL", external),
            ];
            let lighting = compile(LIGHTING.0, &surface_modules(), &flags);
            assert!(
                has_function(&lighting, "surface_light"),
                "{primitive} {external}"
            );
            // `shade` is DynLitMaterial's; an external material has no bindings for it.
            if !external {
                let shade = compile(SHADE.0, &surface_modules(), &flags);
                assert!(has_function(&shade, "shade"), "{primitive}");
            }
        }
    }
    let location = format!("@location({RECEIVER_LOCATION}) @interpolate(flat) receiver: vec2<u32>");
    for source in [
        include_str!("shaders/dynlit.wesl"),
        include_str!("shaders/dynlit_vertex.wesl"),
    ] {
        assert!(source.contains(&location), "{location}");
        assert!(source.contains("MERGED_RECEIVERS"));
    }
}

#[test]
fn material_uniform_layout_matches_wesl() {
    use bevy::render::render_resource::ShaderType;

    use super::DynLitUniform;
    use crate::shared::wesl_check::struct_layout;

    let module = compile(BINDINGS.0, &surface_modules(), &[]);
    let layout = struct_layout(&module, "DynLitUniform");
    assert_eq!(u64::from(layout.size), DynLitUniform::min_size().get());
    let offsets: Vec<u32> = layout.members.iter().map(|(_, offset)| *offset).collect();
    assert_eq!(offsets, [0, 16, 32, 36, 40, 44, 48, 52]);
}

#[test]
fn material_flags_match_wesl() {
    use super::flags;
    let source = BINDINGS.1;
    for (name, value) in [
        ("FLAG_ALPHA_MASK", flags::ALPHA_MASK),
        ("FLAG_UNLIT", flags::UNLIT),
        ("FLAG_BASE_COLOR_TEXTURE", flags::BASE_COLOR_TEXTURE),
        ("FLAG_EMISSIVE_TEXTURE", flags::EMISSIVE_TEXTURE),
        (
            "FLAG_METALLIC_ROUGHNESS_TEXTURE",
            flags::METALLIC_ROUGHNESS_TEXTURE,
        ),
        ("FLAG_NORMAL_MAP", flags::NORMAL_MAP),
        ("FLAG_OCCLUSION_TEXTURE", flags::OCCLUSION_TEXTURE),
        ("FLAG_REFLECTION", flags::REFLECTION),
        ("FLAG_METALLIC_SHADING", flags::METALLIC_SHADING),
    ] {
        assert!(
            source.contains(&format!("const {name}: u32 = {value}u;")),
            "{name} differs"
        );
    }
}

#[test]
fn light_count_scale_matches_the_setting() {
    use crate::shared::DEBUG_LIGHT_COUNT_MAX;
    let line = format!("const DEBUG_LIGHT_COUNT_MAX: f32 = {DEBUG_LIGHT_COUNT_MAX}.0;");
    assert!(SHADE.1.contains(&line), "{line} is missing");
}
